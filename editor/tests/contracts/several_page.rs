//! The page of several things of one kind marked together: what an edit on it leaves in the file of
//! each, and what the marks in a list do.

use editor::app::Editor;
use editor::lists;
use editor::shown::ShownField;
use editor::tabs::{EditorPage, page_in_front};
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{Key, Modifiers};

use crate::page::{Page, file_of};
use crate::support::{self, Window};

const PACK: [&str; 3] = ["wolf", "bear", "cub"];

/// Two creatures that hold their leash apart, and a cub that takes the wolf's.
fn pack() -> Game {
    support::game()
        .npc("wolf", 10.0, json!({}))
        .npc("bear", 10.0, json!({}))
        .edit("npc", "bear", |bear| bear["leash"] = json!(12.0))
        .row(
            "npc",
            "cub",
            json!({ "based_on": path("npc", "wolf"), "name": "Cub" }),
        )
}

fn paths(table: &str, names: &[&str]) -> Vec<String> {
    names.iter().map(|name| path(table, name)).collect()
}

fn files_of(editor: &mut Editor, paths: &[String]) -> Vec<Value> {
    paths.iter().map(|path| file_of(editor, path)).collect()
}

fn leashes(editor: &Editor) -> [f64; 3] {
    PACK.map(|name| {
        let fields = editor.fields_json(&path("npc", name)).expect("an npc");
        fields["leash"].as_f64().expect("a leash")
    })
}

fn state(field: &ShownField) -> String {
    format!("{:?}", field.stands)
}

fn said(editor: &Editor) -> String {
    editor
        .messages
        .newest()
        .map(|message| message.text.clone())
        .unwrap_or_default()
}

#[test]
fn an_edit_of_several_reaches_every_one_as_one_step_and_a_change_of_a_number_works_out_each() {
    let cub = json!({ "based_on": path("npc", "wolf"), "name": "Cub" });
    for (typed, left, tells) in [
        (
            "5",
            [5.0, 5.0, 5.0],
            "2 values in 2 creatures · 1 follows what it is based on",
        ),
        (
            "+50%",
            [12.0, 18.0, 12.0],
            "2 values in 2 creatures · 1 follows what it is based on",
        ),
        (
            "+5",
            [13.0, 17.0, 13.0],
            "2 values in 2 creatures · 1 follows what it is based on",
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(pack(), &scratch);
        let mut page = Page::at(&mut editor, "npc", paths("npc", &PACK));
        let apart = page.field("/leash");
        assert!(
            apart
                .stands
                .mixed()
                .is_some_and(|said| said.starts_with("mixed")),
            "{}",
            state(apart)
        );
        assert!(page.field("/xp").stands.mixed().is_none());
        assert!(page.field("/name").stands.mixed().is_some());

        page.type_in(&mut editor, "/leash", typed);

        assert_eq!(leashes(&editor), left, "{typed}");
        assert_eq!(said(&editor), tells, "{typed}");
        assert_eq!(
            file_of(&mut editor, &path("npc", "cub")),
            cub,
            "{typed}: one that follows its base is left to it"
        );
        for name in ["wolf", "bear"] {
            let npc = file_of(&mut editor, &path("npc", name));
            assert_eq!(npc["name"], name, "what they hold apart stays");
        }

        editor.undo();
        assert_eq!(leashes(&editor), [8.0, 12.0, 8.0], "one undo for all");
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(pack(), &scratch);
    let mut page = Page::at(&mut editor, "npc", paths("npc", &PACK));
    page.type_in(&mut editor, "/name", "Hound");
    let named = files_of(&mut editor, &paths("npc", &PACK));
    assert!(named.iter().all(|npc| npc["name"] == "Hound"));
    let cub = json!({ "based_on": path("npc", "wolf"), "name": "Hound" });
    assert_eq!(named[2], cub, "one based on another states what was set");
}

#[test]
fn the_page_of_several_says_only_what_their_kind_has_and_leaves_a_choice_held_apart_alone() {
    let scratch = tempfile::tempdir().expect("scratch");
    let round = testkit::round_footprint(0.5);
    let game = support::game()
        .sfx("bell")
        .sfx("horn")
        .prop("lamp", json!([]))
        .prop("post", round);
    let mut editor = support::open(game, &scratch);
    let sounds = paths("sound", &["bell", "horn"]);
    let sounds = Page::at(&mut editor, "sound", sounds);
    assert!(sounds.field("/volume").stands.mixed().is_none());
    assert!(
        !sounds.drawn.any(|text| text == "What it does"),
        "nothing of what it does for a kind that does nothing"
    );

    let props = paths("prop", &["lamp", "post"]);
    let before = files_of(&mut editor, &props);
    let mut page = Page::at(&mut editor, "prop", props.clone());
    let footprint = page.field("/footprint");
    assert!(footprint.stands.mixed().is_some(), "{}", state(footprint));
    let at = footprint.rect.left_top() + ui::egui::vec2(200.0, 14.0);
    page.click(&mut editor, at);
    page.press(&mut editor, Key::Escape, Modifiers::NONE);
    assert_eq!(files_of(&mut editor, &props), before);
}

#[test]
fn a_list_they_hold_apart_is_only_replaced_whole_and_a_row_added_to_one_they_share_reaches_all() {
    let skill =
        |types: &[&str]| json!({ "name": "Strike", "icon": "icons/flame.png", "types": types });
    let game = |second: &[&str]| {
        let kinds = ["fire", "smoke"].into_iter();
        kinds
            .fold(support::game(), |game, name| {
                let kind = json!({ "name": name, "icon": "icons/flame.png" });
                game.row("skill_types", name, kind)
            })
            .file("icons/flame.png", testkit::png(32, 32))
            .row("skill", "burning", skill(&["fire"]))
            .row("skill", "choking", skill(second))
    };
    let both = paths("skill", &["burning", "choking"]);
    let types = |editor: &mut Editor| -> Vec<Value> {
        both.iter()
            .map(|path| file_of(editor, path)["types"].clone())
            .collect()
    };

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(&["fire"]), &scratch);
    let mut page = Page::at(&mut editor, "skill", both.clone());
    page.click_on(&mut editor, "Type");
    page.pick(&mut editor, "smoke");
    let all = json!(["fire", "smoke"]);
    assert_eq!(types(&mut editor), [all.clone(), all]);

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(&["smoke"]), &scratch);
    let page = Page::at(&mut editor, "skill", both.clone());
    let list = page.field("/types");
    assert!(list.stands.mixed().is_some(), "{}", state(list));
    let rows = page
        .thing
        .lists
        .iter()
        .find(|list| list.pointer == "/types");
    assert!(
        rows.is_none_or(|list| list.rows.is_empty() && list.add.is_none()),
        "no row of one of them stands for the others"
    );
}

#[test]
fn what_only_some_have_is_added_to_all_as_the_first_has_it_and_its_cross_takes_it_from_all() {
    let light = json!({ "color": [255, 0, 0], "radius": 3.0, "brightness": 1.0, "height": 0.5 });
    let nameplate = json!({ "shown": "always", "hides": ["mana"] });
    let plates = json!({ "boost": { "stat": "armor", "by": 20.0 } });
    let game = || {
        support::game()
            .prop("lamp", json!([]))
            .prop("post", json!([]))
            .edit("prop", "lamp", |lamp| lamp["light"] = light.clone())
            .npc("crier", 10.0, json!({ "nameplate": nameplate.clone() }))
            .npc("mute", 10.0, json!({}))
            .npc("plated", 10.0, json!({ "while_active": [plates.clone()] }))
            .npc("bare", 10.0, json!({}))
    };
    for (table, names, pointer, crossed, held) in [
        ("prop", ["lamp", "post"], "/light", "/light", light.clone()),
        (
            "npc",
            ["crier", "mute"],
            "/nameplate",
            "/nameplate",
            nameplate.clone(),
        ),
        // A row that all have is a row of their list like any other: the cross of the list
        // takes it from all.
        (
            "npc",
            ["plated", "bare"],
            "/while_active/0",
            "/while_active",
            plates.clone(),
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game(), &scratch);
        let both = paths(table, &names);
        let before = files_of(&mut editor, &both);
        let mut page = Page::at(&mut editor, table, both.clone());

        page.take_offer(&mut editor, pointer);
        let laid = |editor: &Editor, path: &str| {
            let fields = editor.fields_json(path).expect("the thing");
            fields.pointer(pointer).cloned().unwrap_or_default()
        };
        assert_eq!(laid(&editor, &both[1]), laid(&editor, &both[0]), "{table}");
        for (name, value) in held.as_object().expect("fields") {
            assert_eq!(laid(&editor, &both[1])[name], *value, "{table} {name}");
        }

        page.mark(&mut editor, crossed);
        for path in &both {
            assert_eq!(laid(&editor, path), Value::Null, "{path}");
        }
        editor.undo();
        editor.undo();
        assert_eq!(files_of(&mut editor, &both), before, "{table}: a step each");
    }
}

#[test]
fn delete_and_duplicate_at_the_head_reach_every_one_even_of_different_kinds() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(pack(), &scratch);
    let marked = vec![path("npc", "bear"), path("npc", "cub")];
    let page = Page::at(&mut editor, "npc", marked);
    let copies = page.several.clone().expect("a head").duplicate;
    let mut page = page;
    page.click(&mut editor, copies.center());
    assert_eq!(support::files(&mut editor).paths_of("npc").len(), 5);
    editor.undo();
    assert_eq!(support::files(&mut editor).paths_of("npc").len(), 3);

    let mixed = vec![path("npc", "bear"), path("body", "bear")];
    let mut page = Page::at(&mut editor, "", mixed.clone());
    assert!(page.drawn.rect("2 things").is_some(), "{:?}", page.drawn);
    assert!(page.thing.fields.is_empty(), "nothing in common to edit");
    let delete = page.several.clone().expect("a head").delete;
    page.click(&mut editor, delete.center());
    let left = support::files(&mut editor);
    assert!(mixed.iter().all(|path| !left.index().is_content(path)));
    editor.undo();
    let back = support::files(&mut editor);
    assert!(mixed.iter().all(|path| back.index().is_content(path)));
}

#[test]
fn clicks_with_ctrl_and_shift_mark_things_together_and_esc_goes_back_to_one() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(pack(), &scratch);
    let mut window = Window::new(1600.0);
    lists::show_list(&mut editor, lists::list_of_kind("npc").expect("a list"));
    let marked = |editor: &Editor| match page_in_front(editor) {
        Some(EditorPage::Rows { keys, .. }) => keys,
        page => page.and_then(|page| page.file()).into_iter().collect(),
    };
    let [wolf, bear, cub] = PACK.map(|name| path("npc", name));
    let click = |window: &mut Window, editor: &mut Editor, path: &str, held: Modifiers| {
        let name = editor.name_of(path);
        let at = window.frame(editor, Vec::new()).leftmost(&name);
        window.click_holding(editor, at, held);
    };

    click(&mut window, &mut editor, &wolf, Modifiers::NONE);
    click(&mut window, &mut editor, &bear, Modifiers::COMMAND);
    click(&mut window, &mut editor, &cub, Modifiers::COMMAND);
    let mut all = marked(&editor);
    all.sort();
    assert_eq!(all, [bear.clone(), cub.clone(), wolf.clone()]);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text == "3 creatures"), "{drawn:?}");
    assert!(drawn.any(|text| text == "An edit here reaches all three."));

    click(&mut window, &mut editor, &cub, Modifiers::COMMAND);
    let mut both = marked(&editor);
    both.sort();
    assert_eq!(
        both,
        [bear.clone(), wolf.clone()],
        "a marked one is taken out"
    );

    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    assert_eq!(marked(&editor).len(), 1, "Esc goes back to one");
    window.press(&mut editor, Key::ArrowDown, Modifiers::NONE);
    window.press(&mut editor, Key::A, Modifiers::COMMAND);
    assert_eq!(marked(&editor).len(), 3, "the keys stay in the list");

    window.press(&mut editor, Key::Escape, Modifiers::NONE);
    let ends = {
        let drawn = window.frame(&mut editor, Vec::new());
        let mut at = [&wolf, &bear, &cub].map(|path| {
            let name = editor.name_of(path);
            (drawn.leftmost(&name), path.clone())
        });
        at.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        at
    };
    window.click_holding(&mut editor, ends[0].0, Modifiers::NONE);
    window.click_holding(&mut editor, ends[2].0, Modifiers::SHIFT);
    assert_eq!(marked(&editor).len(), 3, "Shift marks all between");
}

#[test]
fn a_value_inside_a_row_they_hold_apart_is_told_as_mixed_and_set_for_all_that_have_it() {
    let plate = |by: f64, share: bool| {
        let boost = if share {
            json!({ "stat": "armor", "by": by / 100.0, "share": true })
        } else {
            json!({ "stat": "armor", "by": by })
        };
        json!([{ "boost": boost }])
    };
    let points = [
        ("20", [20.0, 20.0, 20.0]),
        ("+50%", [30.0, 12.0, 9.0]),
        ("-2", [18.0, 6.0, 4.0]),
        ("=-10", [-10.0, -10.0, -10.0]),
        ("+0", [20.0, 8.0, 6.0]),
    ];
    let points = points.map(|(typed, left)| (typed, left, false));
    let per_cent = points.map(|(typed, left, _)| (typed, left, true));
    let signed = ("25%", [25.0, 25.0, 25.0], true);
    for (typed, left, share) in points.into_iter().chain(per_cent).chain([signed]) {
        let scratch = tempfile::tempdir().expect("scratch");
        let (mut editor, all) = plated(&scratch, |by| plate(by, share));
        let mut page = Page::at(&mut editor, "npc", all.clone());
        let amount = amount_of(&page);
        assert_eq!(
            amount.stands.mixed(),
            Some("mixed · 6–20"),
            "{}",
            state(&amount)
        );

        page.type_in(&mut editor, &amount.pointer, typed);

        for (path, left) in all.iter().zip(left) {
            let stated = boost_of(&file_of(&mut editor, path));
            assert_eq!(stated, boost_of(&with(plate(left, share))), "{typed}");
        }
        let bare = file_of(&mut editor, &all[3]);
        assert!(bare.get("while_active").is_none(), "{typed}: {bare}");
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, all) = plated(&scratch, |by| plate(by, false));
    let mut page = Page::at(&mut editor, "npc", all.clone());
    page.click_on(&mut editor, "points");
    let unit = page.drawn.choice("per cent");
    page.click(&mut editor, unit);
    for (path, by) in all.iter().zip([20.0, 8.0, 6.0]) {
        let stated = boost_of(&file_of(&mut editor, path));
        let own = boost_of(&with(plate(by, true)));
        assert_eq!(stated, own, "each its own number");
    }
}

/// Three creatures whose rows `plate` makes of 20, 8 and 6, and one without any.
fn plated(scratch: &tempfile::TempDir, plate: impl Fn(f64) -> Value) -> (Editor, Vec<String>) {
    let mut game = support::game().npc("bare", 10.0, json!({}));
    for (name, amount) in [("cuirass", 20.0), ("greaves", 8.0), ("helm", 6.0)] {
        game = game.npc(name, 10.0, with(plate(amount)));
    }
    let editor = support::open(game, scratch);
    (
        editor,
        paths("npc", &["cuirass", "greaves", "helm", "bare"]),
    )
}

fn with(rows: Value) -> Value {
    json!({ "while_active": rows })
}

/// The amount of the one boost of `file`, and whether it is a share.
fn boost_of(file: &Value) -> (Option<f64>, bool) {
    let boost = &file["while_active"][0]["boost"];
    (boost["by"].as_f64(), boost["share"] == true)
}

fn amount_of(page: &Page) -> ShownField {
    let mut fields = page.thing.fields.iter();
    let field = fields.find(|field| field.label == "By");
    field.expect("the amount").clone()
}
