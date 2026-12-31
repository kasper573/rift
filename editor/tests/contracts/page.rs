//! The page of a thing, or of several marked together, and the table of a kind, drawn frame after
//! frame and worked by what they show.

use editor::app::Editor;
use editor::row_form;
use editor::shown::{
    self, ShownField, ShownFormula, ShownPastedName, ShownPicker, ShownPreview, ShownScriptNode,
    ShownSeveral, ShownSkillTree, ShownTable, ShownThing,
};
use editor::tabs::EditorPage;
use editor::views::spreadsheet;
use engine::core::content::{ContentFile, SETTINGS_FILE, fields_file};
use engine::systems::area::AreaDef;
use engine::systems::area::group::GroupDef;
use serde_json::Value;
use testkit::path;
use ui::egui::{self, Key, Modifiers};

use crate::support::{self, Drawn, Frames, click, key};

pub struct Page {
    frames: Frames,
    table: &'static str,
    keys: Vec<String>,
    show: fn(&mut Editor, &mut egui::Ui, &str, &[String]),
    pub thing: ShownThing,
    pub several: Option<ShownSeveral>,
    pub picker: Option<ShownPicker>,
    pub tree: Option<ShownSkillTree>,
    /// The boxes expressions are typed in that show.
    pub formulas: Vec<ShownFormula>,
    /// The marks of the pauses in the lines that show.
    pub pauses: Vec<egui::Rect>,
    /// Whether the page says its thing has problems.
    pub has_problems: bool,
    pub drawn: Drawn,
}

impl Page {
    pub fn of(editor: &mut Editor, table: &'static str, name: &str) -> Page {
        Page::at(editor, table, vec![path(table, name)])
    }

    /// The page of the things at `keys`, all of `table`.
    pub fn at(editor: &mut Editor, table: &'static str, keys: Vec<String>) -> Page {
        Page::in_window(editor, table, keys, egui::vec2(1000.0, 3000.0))
    }

    pub fn in_window(
        editor: &mut Editor,
        table: &'static str,
        keys: Vec<String>,
        size: egui::Vec2,
    ) -> Page {
        Page::shown_by(
            editor,
            (table, keys),
            size,
            |editor, ui, table, keys| match keys {
                [one] => row_form::show_row(editor, ui, table, one),
                several => row_form::show_rows_tab(editor, ui, table, several),
            },
        )
    }

    /// The page of the game's settings.
    pub fn of_settings(editor: &mut Editor) -> Page {
        let of = ("", vec![SETTINGS_FILE.to_owned()]);
        let tall = egui::vec2(1000.0, 12000.0);
        Page::shown_by(editor, of, tall, |editor, ui, _, _| {
            row_form::settings::show_game(editor, ui);
        })
    }

    fn shown_by(
        editor: &mut Editor,
        (table, keys): (&'static str, Vec<String>),
        size: egui::Vec2,
        show: fn(&mut Editor, &mut egui::Ui, &str, &[String]),
    ) -> Page {
        let mut page = Page {
            frames: Frames::new(size),
            table,
            keys,
            show,
            thing: ShownThing::default(),
            several: None,
            picker: None,
            tree: None,
            formulas: Vec::new(),
            pauses: Vec::new(),
            has_problems: false,
            drawn: Drawn::default(),
        };
        page.settle(editor);
        page
    }

    /// Where what has the keys stands.
    pub fn focused(&self) -> Option<egui::Rect> {
        self.frames.focused()
    }

    pub fn key(&self) -> &str {
        &self.keys[0]
    }

    pub fn run(&mut self, editor: &mut Editor, events: Vec<egui::Event>) {
        if [AreaDef::TABLE, GroupDef::TABLE].contains(&self.table) {
            support::pictured(editor, &self.keys[0]);
        }
        let mut pass = shown::ShownPass::default();
        self.drawn = self.frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            editor.form.landing.end_with(ui.ctx());
            (self.show)(editor, ui, self.table, &self.keys);
            pass = shown::pass(ui.ctx());
        });
        self.thing = pass.thing.unwrap_or_default();
        self.several = pass.several;
        self.picker = pass.picker;
        self.tree = pass.skill_tree;
        self.formulas = pass.formulas;
        let lines = pass.talk_lines.into_iter();
        self.pauses = lines.flat_map(|line| line.pauses).collect();
        self.has_problems = pass.has_problems;
    }

    pub fn settle(&mut self, editor: &mut Editor) {
        editor.finish_busy();
        support::settle_files(editor, |editor| self.run(editor, Vec::new()));
    }

    pub fn click(&mut self, editor: &mut Editor, at: egui::Pos2) {
        for events in click(at) {
            self.run(editor, events);
        }
        self.settle(editor);
    }

    pub fn click_on(&mut self, editor: &mut Editor, text: &str) {
        self.click(editor, self.drawn.at(text));
    }

    pub fn click_with(&mut self, editor: &mut Editor, at: egui::Pos2, button: egui::PointerButton) {
        self.run(editor, vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let event = egui::Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.run(editor, vec![event]);
        }
        self.settle(editor);
    }

    pub fn press(&mut self, editor: &mut Editor, pressed: Key, held: Modifiers) {
        self.run(editor, key(pressed, held));
        self.run(editor, vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle(editor);
    }

    pub fn type_text(&mut self, editor: &mut Editor, text: &str) {
        self.run(editor, vec![egui::Event::Text(text.to_owned())]);
        self.settle(editor);
    }

    /// Where the control that a screen reader calls `name` stands.
    pub fn called(&mut self, editor: &mut Editor, name: &str) -> egui::Rect {
        let (show, table, keys) = (self.show, self.table, &self.keys);
        self.frames.called(name, |ui| show(editor, ui, table, keys))
    }

    pub fn field(&self, pointer: &str) -> &ShownField {
        let field = self
            .thing
            .fields
            .iter()
            .find(|field| field.pointer == pointer);
        field.unwrap_or_else(|| panic!("{pointer} shows: {:?}", self.drawn))
    }

    /// Presses what adds a row to the list at `pointer`.
    pub fn add_to(&mut self, editor: &mut Editor, pointer: &str) {
        let list = self.thing.lists.iter().find(|list| list.pointer == pointer);
        let add = list.and_then(|list| list.add);
        let add = add.unwrap_or_else(|| panic!("{pointer} takes rows: {:?}", self.drawn));
        self.click(editor, add.center());
    }

    /// Adds to the thing what is called `name` among what it can be given.
    pub fn add(&mut self, editor: &mut Editor, name: &str) {
        self.click_on(editor, "+ Add");
        self.type_text(editor, name);
        self.press(editor, Key::Enter, Modifiers::NONE);
    }

    /// Takes what the open list calls `name`.
    pub fn pick(&mut self, editor: &mut Editor, name: &str) {
        self.type_text(editor, name);
        self.press(editor, Key::Enter, Modifiers::NONE);
    }

    /// Picks `to` in the dropdown that stands at `now`.
    pub fn switch(&mut self, editor: &mut Editor, now: &str, to: &str) {
        self.click_on(editor, now);
        self.click(editor, self.drawn.choice(to));
    }

    /// Drags from `from` to `to` with `held` down.
    pub fn drag(&mut self, editor: &mut Editor, from: egui::Pos2, to: egui::Pos2, held: Modifiers) {
        for events in drag((from, to), held) {
            self.run(editor, events);
        }
        self.settle(editor);
    }

    /// Presses the mark beside the field: what takes it off, or brings back what lies under.
    pub fn mark(&mut self, editor: &mut Editor, pointer: &str) {
        let mark = self.field(pointer).mark.expect("a mark beside it");
        self.click(editor, mark.center());
    }

    /// Presses the button beside the field that adds it to all, or takes the value offered.
    pub fn take_offer(&mut self, editor: &mut Editor, pointer: &str) {
        let offer = self.field(pointer).offer.expect("an offer beside it");
        self.click(editor, offer.center());
    }

    /// Types `text` over what the box showing `shown` holds.
    pub fn type_over(&mut self, editor: &mut Editor, shown: &str, text: &str) {
        self.type_at(editor, self.drawn.at(shown), text);
    }

    /// Types `text` in the box of the field at `pointer`, over what it holds.
    pub fn type_in(&mut self, editor: &mut Editor, pointer: &str, text: &str) {
        self.type_at(editor, self.box_of(pointer), text);
    }

    /// The middle of the box of the field at `pointer`.
    pub fn box_of(&self, pointer: &str) -> egui::Pos2 {
        let field = self.field(pointer);
        let says = field.value.clone().unwrap_or_default();
        let within = |rect: &egui::Rect| field.rect.contains(rect.center());
        let held = self.drawn.0.iter();
        let held = held
            .filter(|(drawn, rect)| *drawn == says && within(rect))
            .map(|(_, rect)| rect.center())
            .next_back();
        held.unwrap_or_else(|| {
            panic!(
                "the box of {pointer} says {says:?} in {:?}: {:?}",
                field.rect, self.drawn
            )
        })
    }

    /// Types `text` over what the box at `at` holds.
    pub fn type_at(&mut self, editor: &mut Editor, at: egui::Pos2, text: &str) {
        self.type_unwaited(editor, at, text);
        self.settle(editor);
    }

    /// Types `text` over what the box at `at` holds, drawn once more before the game loads with it.
    pub fn type_unwaited(&mut self, editor: &mut Editor, at: egui::Pos2, text: &str) {
        self.click(editor, at);
        self.press(editor, Key::A, Modifiers::COMMAND);
        self.run(editor, vec![egui::Event::Text(text.to_owned())]);
        self.run(editor, key(Key::Enter, Modifiers::NONE));
        self.run(editor, vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
    }

    pub fn file(&self, editor: &mut Editor) -> Value {
        file_of(editor, self.key())
    }

    /// What is wrong with the page's thing, as its page says it: nothing where all is well.
    pub fn problems(&self, editor: &mut Editor) -> String {
        let found = editor::findings::of_thing(editor, self.key());
        assert_eq!(found.is_some(), self.has_problems, "{:?}", self.drawn);
        found.map_or_else(String::new, |found| found.under_its_name())
    }
}

/// The node written with `word` of the script the page of `thing` shows, the first of them.
pub fn node<'t>(thing: &'t ShownThing, word: &str) -> &'t ShownScriptNode {
    let mut nodes = thing.scripts.iter().flat_map(|script| &script.nodes);
    nodes.find(|node| node.word == word).unwrap_or_else(|| {
        let scripts = thing.scripts.iter().flat_map(|script| &script.nodes);
        let said: Vec<&str> = scripts.map(|node| node.said.as_str()).collect();
        panic!("no {word} among {said:?}")
    })
}

/// The table of a kind.
pub struct Sheet {
    frames: Frames,
    table: &'static str,
    pub shown: ShownTable,
    /// The names a paste asks about.
    pub asked: Vec<ShownPastedName>,
    /// The boxes expressions are typed in that show.
    pub formulas: Vec<ShownFormula>,
    pub drawn: Drawn,
}

impl Sheet {
    pub fn of(editor: &mut Editor, table: &'static str) -> Sheet {
        Sheet::within(editor, table, 1800.0)
    }

    /// The table of `table` in a window `width` wide.
    pub fn within(editor: &mut Editor, table: &'static str, width: f32) -> Sheet {
        let mut sheet = Sheet {
            frames: Frames::new(egui::vec2(width, 900.0)),
            table,
            shown: ShownTable::default(),
            asked: Vec::new(),
            formulas: Vec::new(),
            drawn: Drawn::default(),
        };
        sheet.settle(editor);
        sheet
    }

    pub fn run(&mut self, editor: &mut Editor, events: Vec<egui::Event>) {
        let mut pass = shown::ShownPass::default();
        self.drawn = self.frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            spreadsheet::show(editor, ui, self.table);
            pass = shown::pass(ui.ctx());
        });
        self.shown = pass.table.unwrap_or_default();
        self.asked = pass.paste_asked.unwrap_or_default();
        self.formulas = pass.formulas;
    }

    pub fn settle(&mut self, editor: &mut Editor) {
        support::settle_files(editor, |editor| self.run(editor, Vec::new()));
    }

    /// What the cell of the row at `row` in the column headed `column` says, and where it is.
    pub fn cell(&self, row: &str, column: &str) -> (&str, egui::Rect) {
        let headed = |(_, title, _): &&(String, String, egui::Rect)| title == column;
        let (id, ..) = self
            .shown
            .columns
            .iter()
            .find(headed)
            .unwrap_or_else(|| panic!("a column {column} among {:?}", self.shown.columns));
        let cell = self
            .shown
            .cells
            .iter()
            .find(|cell| cell.row == row && cell.column == *id);
        let cell = cell.unwrap_or_else(|| panic!("a row {row}: {:?}", self.drawn));
        (&cell.text, cell.rect)
    }

    pub fn click(&mut self, editor: &mut Editor, at: egui::Pos2) {
        for events in click(at) {
            self.run(editor, events);
        }
        self.settle(editor);
    }

    pub fn drag(&mut self, editor: &mut Editor, from: egui::Pos2, to: egui::Pos2, held: Modifiers) {
        for events in drag((from, to), held) {
            self.run(editor, events);
        }
        self.settle(editor);
    }

    /// The path of the row called `name` and where its name stands.
    pub fn named(&self, name: &str) -> (String, egui::Rect) {
        let mut names = self.shown.names.iter();
        let row = names.find(|(_, called, _)| called == name);
        let (path, _, rect) = row.unwrap_or_else(|| panic!("a row {name}"));
        (path.clone(), *rect)
    }

    /// Whether something open over the table covers `at`.
    pub fn covered(&self, at: egui::Pos2) -> bool {
        self.frames.covered(at)
    }

    pub fn mark(&mut self, editor: &mut Editor, row: &str, column: &str) {
        let (_, rect) = self.cell(row, column);
        self.click(editor, rect.center());
    }

    pub fn type_text(&mut self, editor: &mut Editor, text: &str) {
        self.run(editor, vec![egui::Event::Text(text.to_owned())]);
        self.settle(editor);
    }

    pub fn press(&mut self, editor: &mut Editor, pressed: Key, held: Modifiers) {
        self.run(editor, key(pressed, held));
        self.run(editor, vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle(editor);
    }

    /// Copies the marked cells: the text a paste brings.
    pub fn copy(&mut self, editor: &mut Editor) -> String {
        self.press(editor, Key::C, Modifiers::COMMAND);
        self.frames.copied.take().expect("cells were copied")
    }

    pub fn send(&mut self, editor: &mut Editor, event: egui::Event) {
        self.run(editor, vec![event]);
        self.settle(editor);
    }

    /// Types `text` over the marked cells and presses `then`.
    pub fn type_over(&mut self, editor: &mut Editor, text: &str, then: Key) {
        self.send(editor, egui::Event::Text(text.to_owned()));
        self.press(editor, then, Modifiers::NONE);
    }
}

/// A page in the editor's window, which is drawn tall enough to show all of it but where a test
/// says how large the window is.
pub struct TallPage {
    frames: Frames,
    pub thing: ShownThing,
    pub picker: Option<ShownPicker>,
    pub preview: Option<ShownPreview>,
    pub drawn: Drawn,
}

impl TallPage {
    pub fn of(editor: &mut Editor, page: EditorPage) -> TallPage {
        TallPage::in_window(editor, page, egui::vec2(1500.0, 9000.0))
    }

    pub fn in_window(editor: &mut Editor, page: EditorPage, size: egui::Vec2) -> TallPage {
        editor.open_page(page);
        let mut page = TallPage {
            frames: Frames::new(size),
            thing: ShownThing::default(),
            picker: None,
            preview: None,
            drawn: Drawn::default(),
        };
        page.settle(editor);
        page
    }

    pub fn run(&mut self, editor: &mut Editor, events: Vec<egui::Event>) {
        let mut pass = shown::ShownPass::default();
        self.drawn = self.frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            editor::shell::show(editor, ui.ctx());
            pass = shown::pass(ui.ctx());
        });
        editor.follow_files();
        self.thing = pass.thing.unwrap_or_default();
        self.picker = pass.picker;
        self.preview = pass.preview;
    }

    pub fn settle(&mut self, editor: &mut Editor) {
        support::settle_files(editor, |editor| self.run(editor, Vec::new()));
    }

    pub fn click(&mut self, editor: &mut Editor, at: egui::Pos2) {
        for events in click(at) {
            self.run(editor, events);
        }
        self.settle(editor);
    }

    pub fn type_text(&mut self, editor: &mut Editor, text: &str) {
        self.run(editor, vec![egui::Event::Text(text.to_owned())]);
        self.settle(editor);
    }

    pub fn press(&mut self, editor: &mut Editor, pressed: Key, held: Modifiers) {
        self.run(editor, key(pressed, held));
        self.run(editor, vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle(editor);
    }

    pub fn click_on(&mut self, editor: &mut Editor, text: &str) {
        self.click(editor, self.drawn.at(text));
    }

    pub fn hold(&mut self, editor: &mut Editor, held: Key, down: bool) {
        let event = egui::Event::Key {
            key: held,
            physical_key: None,
            pressed: down,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        self.run(editor, vec![event]);
    }

    /// Where a picture that is still to come says so.
    pub fn waiting(&self) -> egui::Rect {
        let mut drawn = self.drawn.0.iter();
        let waits = drawn.find(|(text, _)| text.starts_with("Loading") && text.ends_with('…'));
        waits.expect("a picture is waited on").1
    }

    pub fn field(&self, pointer: &str) -> &ShownField {
        let mut fields = self.thing.fields.iter();
        fields
            .find(|field| field.pointer == pointer)
            .unwrap_or_else(|| panic!("the page shows {pointer}"))
    }
}

/// The file the fields of the thing at `path` stand in.
pub fn file_of(editor: &mut Editor, path: &str) -> Value {
    support::files(editor)
        .json_owned(&fields_file(path))
        .expect("its file")
}

fn drag((from, to): (egui::Pos2, egui::Pos2), held: Modifiers) -> [Vec<egui::Event>; 6] {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: held,
    };
    [
        vec![egui::Event::PointerMoved(from)],
        vec![egui::Event::ModifiersChanged(held), button(from, true)],
        vec![egui::Event::PointerMoved(from.lerp(to, 0.5))],
        vec![egui::Event::PointerMoved(to)],
        vec![button(to, false)],
        vec![egui::Event::ModifiersChanged(Modifiers::NONE)],
    ]
}
