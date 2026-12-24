//! What narrows a table: a chip for each filter, changed where it stands.

use ui::egui::{self, Rect, Ui};
use ui::glyph::Mark;
use ui::input::InputField;
use ui::{controls, face, ink, menu, theme};

use super::columns::{CellHolds, ColumnSource, SpreadsheetColumn};
use super::paste::words_for;
use super::rows::{NAME, SheetShown};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::project::Project;
use crate::schema;
use crate::shown::{self, ShownFilterForm};
use crate::user::{FilterTest, TableFilter, TableView};

/// The filters of the table of `table`, and the button that adds one.
pub(super) fn show(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    sheet: &SheetShown,
    view: &mut TableView,
) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let marked = state.marked.as_ref().map(|(_, (_, column))| column);
    let begins = match (marked, state.names.is_empty()) {
        (Some(column), _) => column.clone(),
        (None, false) => NAME.to_owned(),
        (None, true) => {
            let is_unit = |id: &&String| {
                let mut columns = sheet.columns.iter();
                let column = columns.find(|column| column.id == **id);
                column.is_some_and(|column| matches!(column.source, ColumnSource::Unit(_)))
            };
            let added = view.columns.iter().rev().find(|id| !is_unit(id));
            added.map_or(NAME, String::as_str).to_owned()
        }
    };
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let form = FilterForm {
        project,
        table,
        sheet,
        begins,
    };
    let mut removed = None;
    let mut told = Vec::new();
    ui.horizontal_wrapped(|ui| {
        for (index, filter) in view.filters.iter_mut().enumerate() {
            let said = form.said(filter);
            let chip = egui::Frame::new()
                .fill(ink::LIGHT)
                .stroke(egui::Stroke::new(1.0, theme::BORDER))
                .corner_radius(controls::RADIUS)
                .inner_margin(egui::Margin::symmetric(8, 2))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let words = egui::Label::new(face::secondary(&said))
                            .selectable(false)
                            .sense(egui::Sense::click());
                        let pressed = ui.add(words);
                        menu::card(&pressed, WIDTH).as_menu().show(|ui| {
                            if let Some(changed) = form.show(ui, Some(filter)) {
                                *filter = changed;
                                ui.close();
                            }
                        });
                        let cross = controls::remove(ui, &format!("Take off {said}"));
                        if cross.clicked() {
                            removed = Some(index);
                        }
                        (pressed.rect, cross.rect)
                    })
                    .inner
                });
            told.push((said, chip.inner.0, chip.inner.1));
        }
        let add = controls::marked(ui, Mark::Plus, "Filter");
        menu::card(&add, WIDTH).as_menu().show(|ui| {
            if let Some(made) = form.show(ui, None) {
                view.filters.push(made);
                ui.close();
            }
        });
        shown::table(ui.ctx(), |shown| {
            shown.filters = told;
            shown.add_filter = Some(add.rect);
        });
    });
    if let Some(index) = removed {
        view.filters.remove(index);
    }
    ui.add_space(6.0);
}

const WIDTH: f32 = 320.0;

struct FilterForm<'f> {
    project: &'f Project,
    table: &'f str,
    sheet: &'f SheetShown,
    /// The column a new filter is of until another is picked: the one marked, else the one that was
    /// added last, a unit added with what it is of left out.
    begins: String,
}

impl FilterForm<'_> {
    fn column(&self, id: &str) -> Option<&SpreadsheetColumn> {
        self.sheet.columns.iter().find(|column| column.id == id)
    }

    fn title(&self, id: &str) -> String {
        match self.column(id) {
            Some(column) => column.title.clone(),
            None if id == NAME => "Name".to_owned(),
            None => id.to_owned(),
        }
    }

    fn said(&self, filter: &TableFilter) -> String {
        let said = format!("{} {}", self.title(&filter.field), filter.test.words());
        format!("{said} {}", filter.value).trim_end().to_owned()
    }

    /// The filter picked in turn: a column, a test and what it is held against.
    fn show(&self, ui: &mut Ui, held: Option<&TableFilter>) -> Option<TableFilter> {
        let id = ui.id().with("filter");
        let begins = held.cloned().unwrap_or_else(|| TableFilter {
            field: self.begins.clone(),
            test: FilterTest::Is,
            value: String::new(),
        });
        if menu::opened_afresh(ui, id) {
            ui.data_mut(|data| data.insert_temp(id, begins.clone()));
        }
        let mut draft: TableFilter = ui.data(|data| data.get_temp(id)).unwrap_or(begins);
        let before = draft.field.clone();
        let columns = controls::combo(id.with("column"))
            .named("What it filters by")
            .width(ui.available_width())
            .selected_text(self.title(&draft.field))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.field, NAME.to_owned(), "Name");
                for column in self.sheet.columns.iter() {
                    let title = column.title.as_str();
                    ui.selectable_value(&mut draft.field, column.id.clone(), title);
                }
            });
        let column = self.column(&draft.field);
        let root = self.project.shapes.shape_of(self.table);
        let tests = tests_of(column, root);
        if !tests.contains(&draft.test) {
            draft.test = tests[0];
        }
        if before != draft.field {
            draft.value.clear();
        }
        let mut told = ShownFilterForm {
            column: self.title(&draft.field),
            columns: columns.response.rect,
            tests: Vec::new(),
            value: None,
            take: Rect::NOTHING,
        };
        ui.horizontal(|ui| {
            for &test in tests {
                let on = draft.test == test;
                let chip = ui::chip::mode(ui, test.words(), on);
                told.tests.push((test.words().to_owned(), on, chip.rect));
                if chip.clicked() {
                    draft.test = test;
                }
            }
        });
        let compares = !matches!(draft.test, FilterTest::IsSet | FilterTest::IsNotSet);
        let mut done = false;
        if compares {
            let field = InputField::new(&mut draft.value).hint("What").show(ui);
            told.value = Some(field.rect);
            done = field.lost_focus() && ui.input(|input| EditorKey::Confirm.pressed(input));
            done |= self.offered(ui, column, root, &mut draft.value);
        }
        let whole = !compares || !draft.value.trim().is_empty();
        let take = ui
            .add_enabled_ui(whole, |ui| controls::primary(ui, "Filter"))
            .inner;
        done |= take.clicked();
        told.take = take.rect;
        shown::table(ui.ctx(), |shown| shown.filter_form = Some(told));
        ui.data_mut(|data| data.insert_temp(id, draft.clone()));
        (done && whole).then(|| {
            ui.data_mut(|data| data.remove::<TableFilter>(id));
            draft
        })
    }

    /// What cells of `column` can hold, those the text typed finds: whether one was picked.
    fn offered(
        &self,
        ui: &mut Ui,
        column: Option<&SpreadsheetColumn>,
        root: &serde_json::Value,
        value: &mut String,
    ) -> bool {
        let Some(column) = column else {
            return false;
        };
        let typed = value.trim().to_lowercase();
        let mut picked = false;
        let names = self.names(column, root);
        let found: Vec<&String> = names
            .iter()
            .filter(|name| name.to_lowercase().contains(&typed))
            .take(OFFERED)
            .collect();
        for name in found {
            if menu::entry(ui, name.as_str()).clicked() {
                *value = name.clone();
                picked = true;
            }
        }
        picked
    }

    /// What the rows are called that things have in the list `column` shows, or under its headings.
    fn rows_in(&self, column: &SpreadsheetColumn) -> Vec<String> {
        let ColumnSource::First(list) = &column.source else {
            return Vec::new();
        };
        let counted = self.sheet.columns.iter().filter_map(|other| {
            let ColumnSource::Amount(counted) = &other.source else {
                return None;
            };
            let held = counted.stands_alone() && counted.list() == list;
            (held && self.sheet.rows.iter().any(|row| other.get(row).is_some()))
                .then(|| counted.name().to_owned())
        });
        counted.collect()
    }

    fn names(&self, column: &SpreadsheetColumn, root: &serde_json::Value) -> Vec<String> {
        let held = schema::non_null(root, &column.schema);
        let of = match schema::kind(root, held) {
            schema::SchemaKind::Array(item) => schema::resolve(root, item),
            _ => held,
        };
        let rows = self.rows_in(column);
        if !rows.is_empty() {
            return rows;
        }
        if let Some(table) = schema::table_of(of) {
            let keys = self.project.reader().scope().paths_named(table).to_vec();
            let named = |key: &String| crate::forms::name_in(self.project, table, key);
            let mut names: Vec<String> = keys.iter().map(named).collect();
            names.sort();
            return names;
        }
        match column.holds(root) {
            CellHolds::YesOrNo => vec!["yes".to_owned(), "no".to_owned()],
            CellHolds::Named => {
                let words = words_for(self.project, root, column);
                words.into_iter().map(|(_, called)| called).collect()
            }
            _ => Vec::new(),
        }
    }
}

const OFFERED: usize = 8;

/// The tests what a column holds can be put to.
fn tests_of(column: Option<&SpreadsheetColumn>, root: &serde_json::Value) -> &'static [FilterTest] {
    use FilterTest::{Above, Below, Has, HasNot, Is, IsNot, IsNotSet, IsSet};
    let Some(column) = column else {
        return &[Has, HasNot, Is];
    };
    let held = schema::non_null(root, &column.schema);
    match schema::kind(root, held) {
        _ if column.numeric => &[Is, IsNot, Below, Above, IsSet, IsNotSet],
        schema::SchemaKind::Array(_) | schema::SchemaKind::Map(_) => {
            &[Has, HasNot, IsSet, IsNotSet]
        }
        _ if column.holds(root) == CellHolds::Text => &[Has, HasNot, Is, IsSet, IsNotSet],
        _ => &[Is, IsNot, IsSet, IsNotSet],
    }
}
