//! The page a thing is edited on: what each of its fields says of itself, and what each thing done
//! on it leaves in the thing's file.

use editor::app::Editor;
use editor::forms;
use editor::row_form;
use editor::schema::{self, SchemaKind, SchemaShapes};
use engine::core::content::SchemaMark;
use engine::core::vfx::Stage;
use engine::systems::area::prop::PropLight;
use serde_json::{Map, Value, json};
use testkit::{Game, path};
use ui::egui::{self, Key, Modifiers};
use ui::field::FieldState;

use crate::appears::valley;
use crate::page::Page;
use crate::support::{self, Frames, Window};

const BASE: &str = "burning";
const BASED: &str = "scorched";

/// A game of a status and another based on it, which states `own` besides its name.
fn statuses(own: Value) -> Game {
    let mut based = json!({ "based_on": path("status_effect", BASE), "name": "Scorched" });
    merge(&mut based, own);
    status_types(support::game())
        .file("icons/flame.png", testkit::png(32, 32))
        .row(
            "status_effect",
            BASE,
            json!({
                "name": "Burning",
                "icon": "icons/flame.png",
                "kind": "fire",
                "description": "It burns",
                "pop_colour": [255, 0, 0],
            }),
        )
        .row("status_effect", BASED, based)
}

fn status_types(game: Game) -> Game {
    ["fire", "smoke"].into_iter().fold(game, |game, name| {
        game.row(
            "status_types",
            name,
            json!({ "name": name, "icon": "icons/flame.png", "harmful": true }),
        )
    })
}

/// A game of a skill and another based on it, which states `own` besides its name.
fn skills(own: Value) -> Game {
    let game = ["fire", "smoke"]
        .into_iter()
        .fold(support::game(), |game, name| {
            game.row(
                "skill_types",
                name,
                json!({ "name": name, "icon": "icons/flame.png" }),
            )
        });
    game.file("icons/flame.png", testkit::png(32, 32))
        .row(
            "skill",
            BASE,
            json!({ "name": "Strike", "icon": "icons/flame.png", "types": ["fire"] }),
        )
        .row("skill", BASED, based_skill(own))
}

fn based_skill(own: Value) -> Value {
    let mut based = json!({ "based_on": path("skill", BASE), "name": "Scorched" });
    merge(&mut based, own);
    based
}

fn merge(into: &mut Value, more: Value) {
    let (Value::Object(into), Value::Object(more)) = (into, more) else {
        panic!("two objects");
    };
    into.extend(more);
}

fn based(rest: Value) -> Value {
    let mut file = json!({ "based_on": path("status_effect", BASE), "name": "Scorched" });
    merge(&mut file, rest);
    file
}

#[test]
fn each_way_a_value_is_changed_on_a_page_leaves_exactly_that_in_the_file() {
    type Act = fn(&mut Page, &mut Editor);
    let take_off: Act = |page, editor| page.mark(editor, "/description");
    let set: Act = |page, editor| page.type_over(editor, "It burns", "It stings");
    let back: Act = |page, editor| {
        let shown = page.field("/description");
        assert!(
            matches!(shown.stands.state(), FieldState::Changed { back } if back.contains("It burns")),
            "it names the value that returns: {:?}",
            shown.stands
        );
        page.mark(editor, "/description");
    };
    let restore: Act = |page, editor| {
        let shown = page.field("/description");
        assert!(matches!(shown.stands.state(), FieldState::TakenOff { .. }));
        page.mark(editor, "/description");
    };
    let cases: [(&str, Value, Act, Value); 4] = [
        ("own", json!({}), set, json!({ "description": "It stings" })),
        (
            "taken off",
            json!({}),
            take_off,
            json!({ "description": null }),
        ),
        ("back", json!({ "description": "Mild" }), back, json!({})),
        (
            "restored",
            json!({ "description": null }),
            restore,
            json!({}),
        ),
    ];
    for (case, own, act, left) in cases {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(statuses(own), &scratch);
        let before = Page::of(&mut editor, "status_effect", BASED).file(&mut editor);
        let mut page = Page::of(&mut editor, "status_effect", BASED);

        act(&mut page, &mut editor);

        assert_eq!(page.file(&mut editor), based(left), "{case}");
        editor.undo();
        assert_eq!(
            page.file(&mut editor),
            before,
            "{case}: one undo takes it back"
        );
    }
}

#[test]
fn a_list_under_a_thing_is_written_whole_by_its_first_change_and_goes_back_whole() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(skills(json!({})), &scratch);
    let mut page = Page::of(&mut editor, "skill", BASED);
    assert!(matches!(
        page.field("/types").stands.state(),
        FieldState::Inherited { from, .. } if from.contains("Strike")
    ));

    page.click_on(&mut editor, "Type");
    page.pick(&mut editor, "smoke");

    let own = json!({ "types": ["fire", "smoke"] });
    assert_eq!(page.file(&mut editor), based_skill(own));
    assert!(
        page.drawn.rect("as Strike has it").is_some(),
        "{:?}",
        page.drawn
    );

    page.mark(&mut editor, "/types");
    assert_eq!(page.file(&mut editor), based_skill(json!({})));
}

#[test]
fn a_part_is_added_by_its_name_with_only_what_it_needs_and_its_cross_takes_it_off() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .prop("lamp", json!([]))
        .npc("wolf", 10.0, json!([]))
        .letters("low");
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "prop", "lamp");
    let bare = page.file(&mut editor);
    assert!(page.drawn.rect("Light").is_none(), "{:?}", page.drawn);

    page.click_on(&mut editor, "Add");
    page.run(&mut editor, vec![egui::Event::Text("light".to_owned())]);
    page.settle(&mut editor);
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    let lit = page.file(&mut editor);
    let shapes = SchemaShapes::load();
    let root = shapes.shape_of("prop");
    let light = schema::at_pointer(root, root, &lit, "/light").expect("a prop may have a light");
    let written = lit.pointer("/light").expect("lit");
    let needed = schema::required(schema::non_null(root, light));
    let asked: Map<String, Value> = needed
        .iter()
        .map(|name| ((*name).to_owned(), written[*name].clone()))
        .collect();
    let only: PropLight = serde_json::from_value(Value::Object(asked)).expect("what it needs");
    let as_written = serde_json::to_value(only).expect("a light is written");
    assert_eq!(*written, as_written);
    assert!(page.drawn.rect("Light").is_some(), "{:?}", page.drawn);

    page.mark(&mut editor, "/light");
    assert_eq!(page.file(&mut editor), bare);

    let mut page = Page::of(&mut editor, "npc", "wolf");
    page.click_on(&mut editor, "Add");
    page.type_text(&mut editor, "voice");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);
    assert_eq!(
        page.file(&mut editor)["voice"],
        json!({}),
        "how it speaks is the default's, and its letters are its own to say"
    );
    page.type_in(&mut editor, "/voice/pitch", "1.5");
    assert_eq!(page.file(&mut editor)["voice"], json!({ "pitch": 1.5 }));
}

#[test]
fn a_value_that_cannot_be_stays_in_its_box_and_never_reaches_the_file() {
    let game = || {
        support::game()
            .row(
                "shop",
                "stall",
                json!({ "name": "Stall", "buys_back": 100 }),
            )
            .npc("wolf", 10.0, json!([]))
    };
    for (table, name, held, typed, why) in [
        ("shop", "stall", "100", "5.5", "a whole number"),
        ("shop", "stall", "100", "many", "a whole number"),
        ("shop", "stall", "100", "=-3", "0"),
        ("npc", "wolf", "8", "far", "a number"),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game(), &scratch);
        let mut page = Page::of(&mut editor, table, name);
        let before = page.file(&mut editor);

        page.type_over(&mut editor, held, typed);

        assert_eq!(page.file(&mut editor), before, "{typed}");
        assert!(
            editor.messages.newest().is_none(),
            "its place says it alone"
        );
        assert!(page.drawn.rect(typed).is_some(), "{:?}", page.drawn);
        let said = |text: &str| text.contains(why);
        assert!(page.drawn.any(said), "{typed}: {:?}", page.drawn);

        page.press(&mut editor, Key::Escape, Modifiers::NONE);
        assert!(page.drawn.rect(held).is_some(), "{:?}", page.drawn);
        assert!(page.drawn.rect(typed).is_none(), "{:?}", page.drawn);
    }
}

#[test]
fn a_number_typed_as_a_change_of_what_stood_there_is_worked_out() {
    for (typed, written) in [
        ("+5", 13.0),
        ("-2", 6.0),
        ("+25%", 10.0),
        ("*1.5", 12.0),
        ("=10", 10.0),
        ("8", 8.0),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = support::game().npc("wolf", 10.0, json!([]));
        let mut editor = support::open(game, &scratch);
        let mut page = Page::of(&mut editor, "npc", "wolf");

        page.type_over(&mut editor, "8", typed);

        let leash = page.file(&mut editor)["leash"].as_f64();
        assert_eq!(leash, Some(written), "{typed}");
    }
}

/// *On this page* names each part by what adds it, not by what lies within, wherever the page is
/// scrolled to.
#[test]
fn a_long_page_leads_to_each_of_its_parts() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(valley(), &scratch);
    let wolf = vec![path("npc", "wolf")];
    let window = egui::vec2(1000.0, 300.0);
    let mut page = Page::in_window(&mut editor, "npc", wolf, window);
    let parts = |page: &Page| -> Vec<String> {
        let legend = page.thing.legend.iter();
        legend.map(|(title, ..)| title.clone()).collect()
    };
    let all = parts(&page);
    let named = |title: &str| all.iter().any(|part| part == title);
    assert!(named("What it does") && named("Loot"), "{all:?}");
    assert!(!named("Items"), "{all:?}");
    for title in ["Loot", "Skills"] {
        let mut legend = page.thing.legend.iter();
        let part = legend.find(|(part, ..)| part == title);
        let (.., at) = part.expect("the part");
        page.click(&mut editor, at.center());
        assert!(page.drawn.any(|text| text == title), "{:?}", page.drawn);
        assert_eq!(parts(&page), all, "from {title}");
    }
}

#[test]
fn opening_the_page_of_every_kind_and_leaving_it_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = statuses(json!({}))
        .item("ore", json!({ "category": "material" }))
        .prop("lamp", json!([]))
        .quest("letter", json!({}))
        .vfx("spark")
        .shader("glow")
        .sword()
        .group("lamps", json!([{ "type": "thing", "prop": path("prop", "lamp"), "at": { "x": 0.0, "y": 0.0 } }]))
        .memory("bribed", "never");
    let mut editor = support::open(game, &scratch);
    let shapes = SchemaShapes::load();
    let mut opened = 0;
    for table in shapes.tables.keys() {
        let index = support::files(&mut editor).index();
        let Some(first) = index.paths_of(table).next().map(str::to_owned) else {
            continue;
        };
        opened += 1;
        let mut frames = Frames::new(egui::vec2(1000.0, 1400.0));
        for _ in 0..3 {
            frames.run(Vec::new(), |ui| {
                row_form::show_row(&mut editor, ui, table, &first)
            });
        }
        support::files(&mut editor);
        let project = editor.project.as_ref().expect("a project");
        assert!(
            project.history.steps().is_empty(),
            "{table}: opening {first} wrote something"
        );
    }
    assert!(
        opened > 15,
        "the game holds a thing of most kinds: {opened}"
    );
}

/// A shader draws only in the place it is built for, so its page plays an effect's alone.
#[test]
fn a_shaders_page_plays_it_where_it_draws_an_effect_and_says_where_any_other_shows() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .vfx("spark")
        .shader("glow")
        .shader_on("plate", Stage::TEXT);
    let mut editor = support::open(game, &scratch);
    for (name, plays) in [("glow", true), ("plate", false)] {
        editor.open_path(&path("shader", name));
        let drawn = Window::new(1600.0).frame(&mut editor, Vec::new());
        assert_eq!(
            drawn.any(|text| text == "Played on"),
            plays,
            "{name}: {drawn:?}"
        );
        let elsewhere = drawn.any(|text| text.contains("shows where it is used"));
        assert_eq!(elsewhere, !plays, "{name}: {drawn:?}");
    }
}

#[test]
fn basing_a_thing_on_another_and_making_it_stand_alone_change_no_value_it_has() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = statuses(json!({})).row(
        "status_effect",
        "aflame",
        json!({
            "name": "Aflame",
            "icon": "icons/flame.png",
            "kind": "smoke",
            "description": "It burns",
        }),
    );
    let mut editor = support::open(game, &scratch);
    let laid = |editor: &Editor, key: &str| {
        let mut fields = editor.fields_json(key).expect("the status");
        fields.as_object_mut().expect("fields").remove("based_on");
        fields
    };
    let mut page = Page::of(&mut editor, "status_effect", "aflame");
    let before = laid(&editor, page.key());

    page.click_on(&mut editor, "Based on —");
    page.click_on(&mut editor, "Burning");

    assert_eq!(laid(&editor, page.key()), before);
    let file = page.file(&mut editor);
    assert_eq!(
        file,
        json!({
            "based_on": path("status_effect", BASE),
            "name": "Aflame",
            "kind": "smoke",
            "pop_colour": null,
        })
    );

    let off = page.thing.based_on.as_ref().and_then(|based| based.off);
    page.click(&mut editor, off.expect("a cross beside the base").center());
    assert_eq!(laid(&editor, page.key()), before);
    assert_eq!(page.file(&mut editor)["based_on"], Value::Null);

    let page = Page::of(&mut editor, "status_effect", BASE);
    assert_eq!(page.thing.bases, [path("status_effect", BASED)]);
    assert!(
        page.drawn.rect("1 based on this").is_some(),
        "{:?}",
        page.drawn
    );
}

#[test]
fn a_thing_that_lacks_what_it_needs_is_set_right_on_its_page() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = statuses(json!({})).row(
        "status_effect",
        "chilled",
        json!({ "name": "Chilled", "description": "Cold" }),
    );
    let mut editor = support::open_as_is(game, &scratch);
    let mut page = Page::of(&mut editor, "status_effect", "chilled");
    let needs = page.needs.clone().unwrap_or_default();
    assert!(
        needs.contains("an icon") && needs.contains("a kind"),
        "{needs}"
    );
    assert!(matches!(
        page.field("/kind").stands.state(),
        FieldState::Needed
    ));

    page.type_over(&mut editor, "Cold", "Bitter cold");
    assert_eq!(page.file(&mut editor)["description"], "Bitter cold");
}

#[test]
fn a_row_of_a_list_is_moved_copied_and_taken_away_by_the_keys() {
    let wares = |names: &[&str]| -> Value {
        let coin = json!([{ "item": path("item", "coin") }]);
        let ware = |name: &&str| json!({ "item": path("item", name), "price": coin });
        names.iter().map(ware).collect()
    };
    for (pressed, held, left) in [
        (Key::ArrowDown, Modifiers::ALT, ["coal", "ore"].as_slice()),
        (Key::Delete, Modifiers::NONE, &["coal"]),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = ["coin", "ore", "coal"]
            .into_iter()
            .fold(support::game(), |game, item| game.resource(item, 100))
            .row(
                "shop",
                "stall",
                json!({ "name": "Stall", "sells": wares(&["ore", "coal"]) }),
            );
        let mut editor = support::open(game, &scratch);
        let mut page = Page::of(&mut editor, "shop", "stall");
        let mut lists = page.thing.lists.iter();
        let sells = lists.find(|list| list.pointer == "/sells");
        let row = sells.expect("what it sells").rows[0].rect;

        page.click(&mut editor, row.right_bottom() - egui::vec2(3.0, 3.0));
        page.press(&mut editor, pressed, held);

        assert_eq!(page.file(&mut editor)["sells"], wares(left), "{pressed:?}");
    }
}

#[test]
fn tab_walks_every_box_of_a_page_from_the_top_down_and_keeps_what_it_is_on_in_sight() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().npc("wolf", 10.0, json!([]));
    let mut editor = support::open(game, &scratch);
    let window = egui::vec2(1000.0, 500.0);
    let mut page = Page::in_window(&mut editor, "npc", vec![path("npc", "wolf")], window);
    let top = |pointer: &str| page.field(pointer).rect.top();
    let mut drawn = ["/name", "/stats/health", "/leash", "/attitude"];
    drawn.sort_by(|a, b| top(a).total_cmp(&top(b)));
    let mut reached: Vec<String> = Vec::new();
    for _ in 0..120 {
        page.press(&mut editor, Key::Tab, Modifiers::NONE);
        for _ in 0..20 {
            page.run(&mut editor, Vec::new());
        }
        let Some(at) = page.focused() else {
            continue;
        };
        assert!(
            (0.0..window.y).contains(&at.center().y),
            "out of sight at {at:?} after {reached:?}"
        );
        let on = page.thing.fields.iter();
        let on = on.filter(|field| field.rect.contains(at.center()));
        if let Some(field) = on.min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
            && !reached.contains(&field.pointer)
        {
            reached.push(field.pointer.clone());
        }
    }
    let place = |pointer: &str| reached.iter().position(|reached| reached == pointer);
    let [name, health, leash, attitude] =
        ["/name", "/stats/health", "/leash", "/attitude"].map(|pointer| {
            place(pointer).unwrap_or_else(|| panic!("{pointer} is reached: {reached:?}"))
        });
    let mut down = [name, health, leash, attitude];
    down.sort_unstable();
    assert_eq!(drawn.map(|pointer| place(pointer).expect("reached")), down);
}

#[test]
fn every_value_of_every_kind_says_what_it_is_for_has_a_control_and_says_what_empty_means() {
    let shapes = SchemaShapes::load();
    let mut found = Vec::new();
    for (table, shape) in &shapes.tables {
        Walk::new(&shape.shape, &mut found).of(&shape.shape, table);
    }
    Walk::new(&shapes.settings, &mut found).of(&shapes.settings, "game.settings");
    Walk::new(&shapes.rules, &mut found).of(&shapes.rules, "rules");
    found.sort();
    found.dedup();
    assert!(
        found.is_empty(),
        "{} fields:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// Whether what stands at `at` is of a kind whose descriptions are held to a designer's words.
fn in_plain_words(at: &str) -> bool {
    const KINDS: [&str; 9] = [
        "class",
        "game.settings",
        "item",
        "recipe_book",
        "rules",
        "shop",
        "skill",
        "status_effect",
        "test_character",
    ];
    at.split(['/', '<'])
        .next()
        .is_some_and(|kind| KINDS.contains(&kind))
}

/// A walk through every value a kind's type describes.
struct Walk<'a> {
    root: &'a Value,
    /// The types on the way to where it stands, as some hold themselves.
    within: Vec<&'a Value>,
    found: &'a mut Vec<String>,
}

impl<'a> Walk<'a> {
    fn new(root: &'a Value, found: &'a mut Vec<String>) -> Walk<'a> {
        Walk {
            root,
            within: Vec::new(),
            found,
        }
    }

    fn of(&mut self, schema: &'a Value, at: &str) {
        let schema = schema::non_null(self.root, schema);
        if self
            .within
            .iter()
            .any(|around| std::ptr::eq(*around, schema))
        {
            return;
        }
        self.within.push(schema);
        if !forms::has_one_control(schema) {
            match schema::kind(self.root, schema) {
                SchemaKind::Object => self.fields(schema, at),
                SchemaKind::Array(_) if let Some(cells) = schema::cells(self.root, schema) => {
                    for cell in cells {
                        self.of(cell, &format!("{at}/*"));
                    }
                }
                SchemaKind::Array(items) => self.of(items, &format!("{at}/*")),
                SchemaKind::Map(values) => self.of(values, &format!("{at}/*")),
                SchemaKind::Union(variants) => {
                    for variant in variants {
                        let at = format!("{at}<{}>", variant.tag);
                        self.fields(schema::resolve(self.root, variant.schema), &at);
                    }
                }
                SchemaKind::Choice(among) => {
                    let alike: Vec<String> = among.iter().map(|one| schema::told_as(one)).collect();
                    for (index, choice) in among.into_iter().enumerate() {
                        let told = schema::told_as(choice);
                        if alike.iter().filter(|other| **other == told).count() > 1 {
                            self.found
                                .push(format!("{at}: two choices are both {told}"));
                        }
                        let at = format!("{at}<{index}>");
                        if told == "Object" {
                            self.found.push(format!("{at}: no name but {told}"));
                        }
                        match schema::properties(choice).as_slice() {
                            // The only value of a shape is what the shape says it is.
                            [(name, only)] if schema::description(choice).is_some() => {
                                self.of(only, &format!("{at}/{name}"));
                            }
                            _ => self.of(choice, &at),
                        }
                    }
                }
                SchemaKind::Any | SchemaKind::Null => self.found.push(format!("{at}: no control")),
                _ => {}
            }
        }
        self.within.pop();
    }

    fn fields(&mut self, schema: &'a Value, at: &str) {
        let tag = schema::tag_of(schema).map(|(tag, _)| tag);
        let required = schema::required(schema);
        for (name, field) in schema::properties(schema) {
            if tag.as_ref() == Some(name) || name == "based_on" || name == "id" {
                continue;
            }
            let at = format!("{at}/{name}");
            // A script's steps are drawn by the view of the script, not on a page.
            if at == "script/nodes" {
                continue;
            }
            match forms::about(self.root, field) {
                None | Some("") => self.found.push(format!("{at}: says not what it is for")),
                Some(about) if in_plain_words(&at) && about.contains(['`', '_']) => {
                    let said = format!("{at}: says it in the words of code: {about}");
                    self.found.push(said);
                }
                Some(_) => {}
            }
            let optional = !required.contains(&name.as_str()) || schema::is_optional(field);
            let essential = SchemaMark::Essential.is_on(field);
            let silent =
                schema::blank_words(self.root, field).is_none() && schema::usual(field).is_none();
            if optional && !essential && silent && forms::is_on_a_row(self.root, field) {
                self.found.push(format!("{at}: says not what empty means"));
            }
            self.of(field, &at);
        }
    }
}

/// A wolf that leaves ore as it falls, a cub that takes its loot, and a stray with loot of its own.
fn litter() -> Game {
    let loot = |amount: u32| json!([{ "type": "loot", "items": [{ "item": path("item", "ore"), "count": amount }] }]);
    let based = |name: &str| json!({ "based_on": path("npc", "wolf"), "name": name });
    let mut stray = based("Stray");
    stray["modules"] = loot(3);
    support::game()
        .resource("ore", 10)
        .npc("wolf", 10.0, loot(1))
        .row("npc", "cub", based("Cub"))
        .row("npc", "stray", stray)
}

#[test]
fn what_a_thing_does_follows_its_base_whole_until_its_first_change_makes_the_list_its_own() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(litter(), &scratch);
    let mut page = Page::of(&mut editor, "npc", "cub");
    for place in ["/modules", "/modules/0/items"] {
        let stands = page.field(place).stands.clone();
        let from =
            matches!(stands.state(), FieldState::Inherited { from, .. } if from == "from wolf");
        assert!(from, "{place}: {stands:?}");
    }
    assert!(page.drawn.rect("Its own list").is_none());

    page.click_on(&mut editor, "Item");
    assert!(page.file(&mut editor)["modules"].is_array());
    assert!(
        page.drawn.rect("Its own list").is_some(),
        "{:?}",
        page.drawn
    );
    page.mark(&mut editor, "/modules");
    assert!(
        page.file(&mut editor).get("modules").is_none(),
        "it goes back whole"
    );
}

#[test]
fn a_row_added_to_a_list_others_take_asks_which_one_it_is_and_says_who_takes_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(litter(), &scratch);
    let mut page = Page::of(&mut editor, "npc", "wolf");
    let said = "Cub takes this row too. Stray has a list of its own.";
    assert!(page.drawn.rect(said).is_none());
    let under_the_head = |page: &Page| page.thing.fields.first().map(|field| field.rect.top());
    let stood = under_the_head(&page);

    page.click_on(&mut editor, "Item");

    assert!(page.drawn.rect(said).is_some(), "{:?}", page.drawn);
    let added = page.file(&mut editor)["modules"][0]["items"][1].clone();
    assert!(
        added.get("item").is_none(),
        "{added}: only its maker knows which"
    );
    let needs = page.needs.clone().unwrap_or_default();
    assert!(needs.contains("an item for Loot"), "{needs}");
    assert_eq!(
        under_the_head(&page),
        stood,
        "the line that says so has its place kept, so nothing under it moves when it comes"
    );
    editor.open_path(&path("npc", "wolf"));
    let drawn = Window::new(1600.0).frame(&mut editor, Vec::new());
    let said = |(text, _): &&(String, egui::Rect)| text.contains("an item for Loot");
    assert_eq!(
        drawn.0.iter().filter(said).count(),
        1,
        "its window says so once: {drawn:?}"
    );
    let loot = page
        .thing
        .lists
        .iter()
        .find(|list| list.pointer.ends_with("/items"));
    let grips = loot
        .expect("the loot")
        .rows
        .iter()
        .filter(|row| row.marks.grip.is_some());
    assert_eq!(grips.count(), 0, "its order means nothing");
}

#[test]
fn a_condition_added_holds_until_its_maker_says_otherwise_and_comes_in_sight() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(skills(json!({})), &scratch);
    let mut page = Page::of(&mut editor, "skill", BASED);

    page.click_on(&mut editor, "Add");
    page.type_text(&mut editor, "only for");
    page.press(&mut editor, Key::Enter, Modifiers::NONE);

    assert_eq!(
        page.file(&mut editor),
        based_skill(json!({ "requires": true }))
    );
    let (place, shown) = editor
        .form
        .landing
        .marked()
        .expect("what was added is marked");
    assert_eq!(place.pointer, "/requires");
    assert!(shown.is_some(), "and in sight");
}

/// The list a thing's *Used by* opens is as tall as its rows, while the window has room for them.
#[test]
fn the_places_a_thing_is_used_by_all_show_at_once_while_there_is_room() {
    let scratch = tempfile::tempdir().expect("scratch");
    let plank = path("prop", "plank");
    let game = support::game().prop("plank", json!([]));
    let game = (1..=6).fold(game, |game, n| {
        let cap = json!({ "name": format!("Cap {n}"), "category": "material", "look": plank });
        game.item(&format!("cap_{n}"), cap)
    });
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "prop", "plank");

    page.click_on(&mut editor, "Used by 6");

    for n in 1..=6 {
        let cap = format!("Cap {n}");
        assert!(page.drawn.seen(&cap).is_some(), "{cap}: {:?}", page.drawn);
    }
}
