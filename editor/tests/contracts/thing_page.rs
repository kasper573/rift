//! The page a thing is edited on: what each of its fields says of itself, and what each thing done
//! on it leaves in the thing's file.

use editor::app::Editor;
use editor::forms;
use editor::row_form;
use editor::schema::{self, SchemaKind, SchemaShapes};
use editor::shown::{self, ShownField, ShownThing};
use engine::core::content::{SchemaMark, fields_file};
use serde_json::{Value, json};
use testkit::{Game, path};
use ui::egui::{self, Key, Modifiers};
use ui::field::FieldState;

use crate::support::{self, Drawn, Frames, click, key};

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

/// The page of a thing drawn frame after frame, worked by what it shows of its fields.
struct Page {
    frames: Frames,
    table: &'static str,
    key: String,
    thing: ShownThing,
    /// What the page says its thing still needs.
    needs: Option<String>,
    drawn: Drawn,
}

impl Page {
    fn of(editor: &mut Editor, table: &'static str, name: &str) -> Page {
        let mut page = Page {
            frames: Frames::new(egui::vec2(1000.0, 1400.0)),
            table,
            key: path(table, name),
            thing: ShownThing::default(),
            needs: None,
            drawn: Drawn::default(),
        };
        page.settle(editor);
        page
    }

    fn run(&mut self, editor: &mut Editor, events: Vec<egui::Event>) {
        let mut thing = ShownThing::default();
        let mut needs = None;
        self.drawn = self.frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            row_form::show_row(editor, ui, self.table, &self.key);
            let pass = shown::pass(ui.ctx());
            needs = pass.needs;
            thing = pass.thing.unwrap_or_default();
        });
        self.thing = thing;
        self.needs = needs;
    }

    fn settle(&mut self, editor: &mut Editor) {
        for _ in 0..3 {
            self.run(editor, Vec::new());
        }
        support::files(editor);
        self.run(editor, Vec::new());
    }

    fn click(&mut self, editor: &mut Editor, at: egui::Pos2) {
        for events in click(at) {
            self.run(editor, events);
        }
        self.settle(editor);
    }

    fn click_on(&mut self, editor: &mut Editor, text: &str) {
        self.click(editor, self.drawn.at(text));
    }

    fn press(&mut self, editor: &mut Editor, pressed: Key, held: Modifiers) {
        self.run(editor, key(pressed, held));
        self.run(editor, vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle(editor);
    }

    fn field(&self, pointer: &str) -> &ShownField {
        let field = self
            .thing
            .fields
            .iter()
            .find(|field| field.pointer == pointer);
        field.unwrap_or_else(|| panic!("{pointer} shows: {:?}", self.drawn))
    }

    /// Presses the mark beside the field: what takes it off, or brings back what lies under.
    fn mark(&mut self, editor: &mut Editor, pointer: &str) {
        let mark = self.field(pointer).mark.expect("a mark beside it");
        self.click(editor, mark.center());
    }

    /// Types `text` over what the box showing `shown` holds.
    fn type_over(&mut self, editor: &mut Editor, shown: &str, text: &str) {
        self.click(editor, self.drawn.at(shown));
        self.press(editor, Key::A, Modifiers::COMMAND);
        self.run(editor, vec![egui::Event::Text(text.to_owned())]);
        self.press(editor, Key::Enter, Modifiers::NONE);
    }

    fn file(&self, editor: &mut Editor) -> Value {
        support::files(editor)
            .json_owned(&fields_file(&self.key))
            .expect("its file")
    }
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

    let own = json!({ "types": ["fire", "smoke"] });
    assert_eq!(page.file(&mut editor), based_skill(own));
    assert!(
        page.drawn.rect("Its own list").is_some(),
        "{:?}",
        page.drawn
    );

    page.mark(&mut editor, "/types");
    assert_eq!(page.file(&mut editor), based_skill(json!({})));
}

#[test]
fn a_part_is_added_by_its_name_with_only_what_it_needs_and_its_cross_takes_it_off() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().prop("lamp", json!({ "type": "none" }));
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
    let written = lit
        .pointer("/light")
        .and_then(Value::as_object)
        .expect("lit");
    let mut names: Vec<&str> = written.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut needed = schema::required(schema::non_null(root, light));
    needed.sort_unstable();
    assert_eq!(names, needed);
    assert!(page.drawn.rect("Light").is_some(), "{:?}", page.drawn);

    page.mark(&mut editor, "/light");
    assert_eq!(page.file(&mut editor), bare);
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

#[test]
fn opening_the_page_of_every_kind_and_leaving_it_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = statuses(json!({}))
        .item("ore", json!({ "category": "material" }))
        .prop("lamp", json!({ "type": "none" }))
        .quest("letter", json!({}))
        .vfx("spark")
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
        opened > 20,
        "the game holds a thing of most kinds: {opened}"
    );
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
    let before = laid(&editor, &page.key);

    page.click_on(&mut editor, "Based on —");
    page.click_on(&mut editor, "Burning\nburning.status_effect");

    assert_eq!(laid(&editor, &page.key), before);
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
    assert_eq!(laid(&editor, &page.key), before);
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
    let list = |names: &[&str]| json!({ "types": names });
    for (pressed, held, left) in [
        (Key::ArrowDown, Modifiers::ALT, list(&["smoke", "fire"])),
        (Key::Delete, Modifiers::NONE, list(&["smoke"])),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(skills(list(&["fire", "smoke"])), &scratch);
        let mut page = Page::of(&mut editor, "skill", BASED);
        let row = page.drawn.rect("fire").expect("the first row");
        let beside_the_box = egui::pos2(row.right() + 420.0, row.center().y);

        page.click(&mut editor, beside_the_box);
        page.press(&mut editor, pressed, held);

        assert_eq!(page.file(&mut editor), based_skill(left), "{pressed:?}");
    }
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
                    for (index, choice) in among.into_iter().enumerate() {
                        let at = format!("{at}<{index}>");
                        let told = schema::told_as(choice);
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
            if forms::about(self.root, field).is_none_or(str::is_empty) {
                self.found.push(format!("{at}: says not what it is for"));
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
