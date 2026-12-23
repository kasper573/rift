//! The page of a thing, or of several marked together, drawn frame after frame and worked by what it
//! shows of its fields.

use editor::app::Editor;
use editor::row_form;
use editor::shown::{self, ShownField, ShownPicker, ShownSeveral, ShownThing};
use engine::core::content::fields_file;
use serde_json::Value;
use testkit::path;
use ui::egui::{self, Key, Modifiers};

use crate::support::{self, Drawn, Frames, click, key};

pub struct Page {
    frames: Frames,
    table: &'static str,
    keys: Vec<String>,
    pub thing: ShownThing,
    pub several: Option<ShownSeveral>,
    pub picker: Option<ShownPicker>,
    /// What the page says its thing still needs.
    pub needs: Option<String>,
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
        let mut page = Page {
            frames: Frames::new(size),
            table,
            keys,
            thing: ShownThing::default(),
            several: None,
            picker: None,
            needs: None,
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
        let mut pass = shown::ShownPass::default();
        self.drawn = self.frames.run(events, |ui| {
            shown::begin(ui.ctx(), true, Vec::new());
            match self.keys.as_slice() {
                [one] => row_form::show_row(editor, ui, self.table, one),
                several => row_form::show_rows_tab(editor, ui, self.table, several),
            }
            pass = shown::pass(ui.ctx());
        });
        self.thing = pass.thing.unwrap_or_default();
        self.several = pass.several;
        self.picker = pass.picker;
        self.needs = pass.needs;
    }

    pub fn settle(&mut self, editor: &mut Editor) {
        for _ in 0..3 {
            self.run(editor, Vec::new());
        }
        support::files(editor);
        self.run(editor, Vec::new());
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

    pub fn press(&mut self, editor: &mut Editor, pressed: Key, held: Modifiers) {
        self.run(editor, key(pressed, held));
        self.run(editor, vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle(editor);
    }

    pub fn type_text(&mut self, editor: &mut Editor, text: &str) {
        self.run(editor, vec![egui::Event::Text(text.to_owned())]);
        self.settle(editor);
    }

    pub fn field(&self, pointer: &str) -> &ShownField {
        let field = self
            .thing
            .fields
            .iter()
            .find(|field| field.pointer == pointer);
        field.unwrap_or_else(|| panic!("{pointer} shows: {:?}", self.drawn))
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
        let field = self.field(pointer);
        let says = field.value.clone().unwrap_or_default();
        let within = |rect: &egui::Rect| field.rect.contains(rect.center());
        let held = self.drawn.0.iter();
        let held = held
            .filter(|(drawn, rect)| *drawn == says && within(rect))
            .map(|(_, rect)| rect.center())
            .next_back();
        let at = held.unwrap_or_else(|| {
            panic!(
                "the box of {pointer} says {says:?} in {:?}: {:?}",
                field.rect, self.drawn
            )
        });
        self.type_at(editor, at, text);
    }

    fn type_at(&mut self, editor: &mut Editor, at: egui::Pos2, text: &str) {
        self.click(editor, at);
        self.press(editor, Key::A, Modifiers::COMMAND);
        self.run(editor, vec![egui::Event::Text(text.to_owned())]);
        self.press(editor, Key::Enter, Modifiers::NONE);
    }

    pub fn file(&self, editor: &mut Editor) -> Value {
        file_of(editor, self.key())
    }
}

/// The file the fields of the thing at `path` stand in.
pub fn file_of(editor: &mut Editor, path: &str) -> Value {
    support::files(editor)
        .json_owned(&fields_file(path))
        .expect("its file")
}
