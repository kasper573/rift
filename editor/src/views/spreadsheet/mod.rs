//! The table of a kind: a row a thing and a column a field, or the rows of one of the tables of the
//! game's rules. Numbers are typed over many cells at once, each showing what it becomes before
//! anything is written.

mod cells;
mod columns;
mod filters;
mod formula;
mod names;
mod paste;
mod rows;
mod typing;

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use engine::core::content::table_of;
use engine::core::script::ValueType;
use engine::systems::registry;
use serde_json::Value;
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, Rect, Ui, Vec2};
use ui::expression::{ExpressionField, ExpressionHelp};
use ui::going_on::Way;
use ui::grid::{Grid, GridAct, GridCell, GridColumn, GridRange, GridRows, GridShown};
use ui::input::{self, InputField};
use ui::link::LinkPress;
use ui::{controls, ends, face, field, form, menu, theme, words};

use self::columns::{CellHolds, ColumnSource, SpreadsheetColumn, USED_BY, two_places};
use self::formula::{Formula, TableColumns};
pub use self::rows::{SheetShown, SpreadsheetRow, sheet_of};
use self::rows::{save_view, view_of};
use self::typing::CellWrite;
use crate::app::Editor;
use crate::clipboard::Clipboard;
use crate::expression::kind_of;
use crate::forms::{self, FormCx, FormState};
use crate::icons;
use crate::keymap::EditorKey;
use crate::lists;
use crate::naming;
use crate::project::{Project, RowSelection};
use crate::relative::is_relative;
use crate::row_form::rows::hold_no_number;
use crate::row_form::tune::SfxTuneField;
use crate::rules;
use crate::shown::{self, ShownCell, ShownFormula, ShownTable};
use crate::tabs::EditorPage;
use crate::user::{FilterTest, TableFilter, TableView};
use crate::views::look_paste;

/// How a column's cells are shown and edited: as a form of their schema, or with an editor of their
/// own.
#[derive(Clone, Copy, Debug)]
pub enum CellKind {
    Form,
    /// A sound's volume or pitch, on a slider.
    Tune(&'static SfxTuneField),
    /// How somebody looks, on the look card.
    Look,
    /// What one body shows of something worn.
    Worn,
    /// The pairs of stances that make another.
    Pairs,
}

/// A cell by the key of its row and the id of its column, which stay as the table is sorted.
pub type CellAt = (String, String);

#[derive(Default)]
pub struct SpreadsheetState {
    /// The corners of the marked cells: the one marked first, and the one marked last.
    pub marked: Option<(CellAt, CellAt)>,
    /// The rows whose names are marked, by their keys.
    pub names: Vec<String>,
    /// What is being typed over the marked cells.
    typing: Option<CellTyping>,
    /// The cell whose editor is open over the table.
    opened: Option<OpenedCell>,
    pub(crate) naming: Option<names::RowNaming>,
    formula: Option<FormulaDraft>,
    /// A column shown whether or not the view does: the one the table was opened at.
    sought: Option<String>,
    /// Whether the marked cell is still to be brought in sight.
    bring: bool,
    /// The column just added to those shown, still to be brought in sight.
    bring_column: Option<String>,
    form: FormState,
    waiting: Option<paste::WaitingPaste>,
    written: Option<names::AlsoWritten>,
    built: rows::SheetBuilt,
}

struct CellTyping {
    text: String,
    /// What the box opened with, where it was the cell's own.
    opened_with: Option<String>,
    refused: Option<String>,
    /// Whether the box has the keys yet.
    reached: bool,
}

impl CellTyping {
    /// What is typed over the cells: nothing while the box says what it opened with and that would
    /// read as a change, as a number below zero does.
    fn over(&self) -> Option<&str> {
        let untouched = self.opened_with.as_ref() == Some(&self.text) && is_relative(&self.text);
        (!untouched).then_some(self.text.as_str())
    }
}

struct OpenedCell {
    at: CellAt,
    fresh: bool,
    /// Whether all there is of it is the list that opened with it, so closing that closes the cell.
    is_list: bool,
}

impl OpenedCell {
    fn fresh(at: CellAt) -> OpenedCell {
        OpenedCell {
            at,
            fresh: true,
            is_list: false,
        }
    }
}

/// An expression being typed, in the place of the one that stood `before`.
struct FormulaDraft {
    before: Option<String>,
    text: String,
    refused: Option<String>,
    reached: bool,
}

enum CellEdit {
    Open,
    Committed(Value),
    /// The cell wrote its own edits as it went and is closed.
    Done,
    Cancelled,
}

pub use self::paste::TableClip;
pub(crate) use self::paste::{PasteAnswers, ask as ask_pasted, look as paste_look};

pub fn show(editor: &mut Editor, ui: &mut Ui, table: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            sheet(editor, ui, table);
        });
}

fn sheet(editor: &mut Editor, ui: &mut Ui, table: &str) {
    let Some(mut sheet) = sheet_of(editor, table) else {
        return;
    };
    let mut view = sheet.view.clone();
    head(editor, ui, table, &sheet, &mut view);
    if rules::lists(table) {
        names::also_written(editor, ui, table);
    } else {
        filters::show(editor, ui, table, &sheet, &mut view);
    }
    formula_box(editor, ui, table, &sheet, &mut view);
    paste::ask(editor, ui, table);
    if view != sheet.view {
        let mut columns = view.columns.iter();
        let added = columns.find(|id| !sheet.view.columns.contains(id)).cloned();
        editor.views.spreadsheet.view_or_default(table).bring_column = added;
        save_view(editor, table, view.clone());
        match sheet_of(editor, table) {
            Some(again) => sheet = again,
            None => return,
        }
    }
    let sought = editor
        .views
        .spreadsheet
        .view_or_default(table)
        .sought
        .clone();
    if let Some(sought) = sought
        && !sheet.view.columns.contains(&sought)
        && sheet.columns.iter().any(|column| column.id == sought)
    {
        sheet.view.columns.insert(0, sought);
    }
    body(editor, ui, table, &sheet);
}

fn head(editor: &mut Editor, ui: &mut Ui, table: &str, sheet: &SheetShown, view: &mut TableView) {
    let title = title_of(table);
    let counted = match sheet.rows.len() {
        _ if rules::lists(table) => {
            format!("{} · one file", words::counted(sheet.total, "row"))
        }
        shown if shown == sheet.total => shown.to_string(),
        shown => format!("{shown} of {}", sheet.total),
    };
    ui.horizontal(|ui| {
        ui.set_min_height(controls::CONTROL_HEIGHT);
        ends::show(
            ui,
            editor,
            |_, ui| {
                ui.label(theme::strong(title).size(20.0));
                ui.label(face::small_faint(counted));
            },
            |editor, ui| {
                let plain = !rules::lists(table);
                let columns = controls::dropdown(ui, "Columns");
                egui::Popup::menu(&columns)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .width(COLUMNS_WIDTH)
                    .show(|ui| pick_columns(ui, sheet, view));
                let mut told = [Some(columns.rect), None, None];
                if plain {
                    let work = controls::button(ui, "Expression column…").on_hover_text(
                        "Worked out from the other columns of each row, and never written to the game",
                    );
                    told[1] = Some(work.rect);
                    if work.clicked() {
                        begin_formula(editor, table, None);
                    }
                }
                if plain {
                    let new = format!("+ New {}", lists::one_of_kind(table));
                    let cap = EditorKey::New.cap();
                    let new = controls::keyed(ui, &new, Some(&cap), true);
                    told[2] = Some(new.rect);
                    if new.clicked() {
                        naming::begin_new(editor, table);
                    }
                }
                shown::table(ui.ctx(), |shown| {
                    [shown.columns_button, shown.work_out, shown.new] = told;
                });
            },
        );
    });
    ui.add_space(6.0);
}

const COLUMNS_WIDTH: f32 = 300.0;

/// What the table of `table` is headed.
pub(crate) fn title_of(table: &str) -> String {
    if rules::lists(table) {
        return rules::title(table);
    }
    lists::list_of_kind(table).map_or_else(|| table.to_owned(), |list| list.title.to_owned())
}

/// Every column there is, each ticked while it is shown.
fn pick_columns(ui: &mut Ui, sheet: &SheetShown, view: &mut TableView) {
    let id = ui.id().with("find a column");
    if menu::opened_afresh(ui, id) {
        clear_draft(ui, id);
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let search = menu::search_box(ui, &mut typed, "Find a column");
    let entered = search.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    input::default_focus(ui, &search);
    if search.changed() {
        set_draft(ui, id, &typed);
    }
    let typed = typed.trim().to_lowercase();
    let mut takes_first = entered && !typed.is_empty();
    egui::ScrollArea::vertical()
        .max_height(420.0)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for column in sheet.columns.iter() {
                if !column.title.to_lowercase().contains(&typed) {
                    continue;
                }
                let mut on = view.columns.contains(&column.id);
                let ticked = controls::check(ui, &mut on, column.title.as_str());
                let entered = std::mem::take(&mut takes_first);
                on ^= entered;
                let changed = ticked.changed() || entered;
                if let Some(about) = &column.about {
                    ticked.on_hover_text(about);
                }
                let unit = column.unit_beside(&sheet.columns);
                if changed && on {
                    view.columns.push(column.id.clone());
                    let unit = unit.filter(|unit| !view.columns.contains(&unit.id));
                    view.columns.extend(unit.map(|unit| unit.id.clone()));
                } else if changed {
                    let unit = unit.map(|unit| &unit.id);
                    view.columns
                        .retain(|id| *id != column.id && Some(id) != unit);
                    if let ColumnSource::Formula(formula) = &column.source {
                        view.formulas.retain(|text| *text != formula.text);
                    }
                }
            }
        });
}

fn begin_formula(editor: &mut Editor, table: &str, before: Option<String>) {
    editor.views.spreadsheet.view_or_default(table).formula = Some(FormulaDraft {
        text: before.clone().unwrap_or_default(),
        before,
        refused: None,
        reached: false,
    });
}

/// The box the expression of a column is typed in, while one is.
fn formula_box(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    sheet: &SheetShown,
    view: &mut TableView,
) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some(mut draft) = state.formula.take() else {
        return;
    };
    let mut keeps = true;
    ui.horizontal(|ui| {
        ui.label(face::secondary("Expression"));
        let columns = TableColumns(&sheet.columns);
        let row = egui::vec2(
            ui.available_width() - BESIDE_FORMULA,
            controls::CONTROL_HEIGHT,
        );
        let field = ExpressionField {
            id: ui.id().with("expression column"),
            hint: "Price / (Price + 50)",
            help: ExpressionHelp {
                about: "Worked out for each row from its other columns. Type numbers and the names \
                        of columns, joined by signs and brackets: Price / (Price + 50).",
                takes: &[kind_of(ValueType::Number)],
            },
            refused: draft.refused.is_some(),
            focus: !std::mem::replace(&mut draft.reached, true),
        };
        let down = egui::Layout::top_down(egui::Align::Min);
        let field =
            ui.allocate_ui_with_layout(row, down, |ui| field.show(ui, &mut draft.text, &columns));
        let field = field.inner;
        shown::table(ui.ctx(), |shown| shown.formula = Some(field.rect));
        if shown::probed(ui.ctx()) {
            let wrong = Formula::read(&draft.text, &sheet.columns).err();
            let wrong = wrong.filter(|_| !draft.text.trim().is_empty());
            let told = ShownFormula {
                pointer: String::new(),
                text: draft.text.clone(),
                rect: field.rect,
                help: field.help,
                offers: field.offered.iter().map(Way::text).collect(),
                result: None,
                wrong: wrong.map(|wrong| (wrong.at.start, wrong.at.end, wrong.said)),
                typing: field.line.has_focus(),
            };
            shown::formula(ui.ctx(), told);
        }
        let field = field.line;
        if field.changed() {
            draft.refused = None;
        }
        let confirmed = field.lost_focus() && ui.input(|input| EditorKey::Confirm.pressed(input));
        let left = field.lost_focus() && ui.input(|input| EditorKey::Cancel.pressed(input));
        let done = controls::button(ui, "Done").clicked();
        let crossed = controls::remove(ui, "Leave it").clicked();
        if left || crossed {
            keeps = false;
        } else if confirmed || done {
            match Formula::read(&draft.text, &sheet.columns) {
                Ok(formula) => {
                    take_formula(view, draft.before.as_deref(), &formula.text);
                    keeps = false;
                }
                Err(wrong) => {
                    draft.refused = Some(wrong.said);
                    field.request_focus();
                }
            }
        }
    });
    if let Some(refused) = &draft.refused {
        field::refusal(ui, refused);
    }
    ui.add_space(6.0);
    if keeps {
        editor.views.spreadsheet.view_or_default(table).formula = Some(draft);
    }
}

/// The room of what stands after the box: what takes it, and what leaves it.
const BESIDE_FORMULA: f32 = 90.0;

fn take_formula(view: &mut TableView, before: Option<&str>, text: &str) {
    let id = columns::formula_id(text);
    match before {
        Some(before) => {
            let was = columns::formula_id(before);
            for known in view.formulas.iter_mut().filter(|known| *known == before) {
                *known = text.to_owned();
            }
            for column in view.columns.iter_mut().filter(|column| **column == was) {
                *column = id.clone();
            }
        }
        None if !view.formulas.iter().any(|known| known == text) => {
            view.formulas.push(text.to_owned());
            view.columns.push(id);
        }
        None => {}
    }
}

/// What is typed over the marked cells, and those it changes, each by its row and its column.
struct TypedOver {
    text: String,
    reached: HashSet<(String, String)>,
}

impl TypedOver {
    fn of(
        project: &Project,
        sheet: (&SheetShown, &[SpreadsheetColumn]),
        range: GridRange,
        text: &str,
    ) -> TypedOver {
        let cells = typing::reached(project, marked_cells(sheet, range), text);
        let reached = cells
            .into_iter()
            .map(|(row, column)| (row.key.clone(), column.id.clone()));
        TypedOver {
            text: text.to_owned(),
            reached: reached.collect(),
        }
    }
}

/// The table itself as it is drawn: what its cells say, and what they would hold.
struct Drawn<'d> {
    ctx: egui::Context,
    editor: &'d mut Editor,
    table: &'d str,
    sheet: &'d SheetShown,
    picked: &'d [SpreadsheetColumn],
    marked: Option<GridRange>,
    typed: Option<TypedOver>,
    icon_budget: u32,
    pressed: Option<names::NamePress>,
    name_rects: Vec<(usize, Rect)>,
    grips: bool,
}

fn change_typed(
    editor: &Editor,
    sheet: (&SheetShown, &[SpreadsheetColumn]),
    range: Option<GridRange>,
    typed: Option<String>,
) -> Option<TypedOver> {
    let project = editor.project.as_ref()?;
    Some(TypedOver::of(project, sheet, range?, &typed?))
}

impl GridRows for Drawn<'_> {
    fn cell(&mut self, row: usize, column: usize) -> GridCell {
        let Some(project) = self.editor.project.as_ref() else {
            return GridCell::default();
        };
        let root = project.shapes.shape_of(self.table);
        let (sheet, picked) = (self.sheet, self.picked);
        let (at, of) = (&sheet.rows[row], &picked[column]);
        let text = of.text(project, root, at);
        let marked = self.marked.is_some_and(|marked| marked.holds(row, column));
        let typed = self.typed.as_ref().filter(|typed| {
            marked && of.editable() && typed.reached.contains(&(at.key.clone(), of.id.clone()))
        });
        let typed = typed.map(|typed| typed.text.as_str());
        let read = typed.map(|typed| typing::read_cell(project, root, (at, of), typed));
        let becomes = match (&read, typed) {
            (Some(Ok(Some(value))), _) => Some(of.said(project, root, value)),
            _ => None,
        };
        let cornered = typed.is_some_and(|typed| {
            is_relative(typed)
                && of.holds(root) == CellHolds::Number { whole: true }
                && crate::relative::number_typed(typed, of.number(at), false)
                    .is_some_and(|number| number.fract() != 0.0)
        });
        let colors = of.colors(root, at);
        let unsaid = (text.is_empty() && rules::lists(self.table))
            .then(|| of.unsaid(project, root))
            .flatten();
        let inherited = unsaid.is_some() || of.field().is_some_and(|field| at.inherits(&field));
        let seen = matches!(of.cell, CellKind::Worn) && !text.is_empty();
        let picture = seen.then(|| names::picture_of(self, at)).flatten();
        GridCell {
            inherited,
            barred: !of.takes(at),
            becomes: becomes.filter(|becomes| *becomes != text),
            cornered,
            text: match unsaid {
                Some(unsaid) => unsaid,
                None if colors.is_empty() => text,
                None => String::new(),
            },
            colors,
            picture: picture.and_then(icons::PictureTexture::image),
        }
    }

    fn name(&mut self, ui: &mut Ui, row: usize, rect: Rect) -> String {
        names::show(self, ui, row, rect)
    }
}

fn body(editor: &mut Editor, ui: &mut Ui, table: &str, sheet: &SheetShown) {
    let picked = sheet.picked();
    let root = editor.shapes.shape_of(table);
    let grid = egui::Id::new(("spreadsheet-grid", table));
    let state = editor.views.spreadsheet.view_or_default(table);
    let range = state.marked.as_ref().and_then(|(from, to)| {
        Some(GridRange {
            from: place_of(sheet, &picked, from)?,
            to: place_of(sheet, &picked, to)?,
        })
    });
    let named: Vec<usize> = (sheet.rows.iter().enumerate())
        .filter(|(_, row)| state.names.contains(&row.key))
        .map(|(index, _)| index)
        .collect();
    let typed = state.typing.as_ref().and_then(CellTyping::over);
    let typed = typed.map(str::to_owned);
    let sought = std::mem::take(&mut state.bring).then_some(range).flatten();
    let sought = sought.map(|range| range.to);
    let added = state.bring_column.take();
    let added = added.and_then(|added| picked.iter().position(|column| column.id == added));
    let sorted = sheet.view.sorted_by.as_ref().map(|by| {
        let column = picked.iter().position(|column| column.id == *by);
        (column, sheet.view.descending)
    });
    let of_grid: Vec<GridColumn> = picked
        .iter()
        .map(|column| GridColumn {
            id: column.id.clone(),
            title: column.title.clone(),
            about: column.about.clone(),
            width: column.width(root),
            ends: column.numeric,
        })
        .collect();
    let foot = FOOT + if rules::lists(table) { ADDER } else { 0.0 };
    let probed = shown::probed(ui.ctx());
    let one = if rules::lists(table) {
        "Name".to_owned()
    } else {
        words::capitalised(&lists::one_of_kind(table))
    };
    let typed = change_typed(editor, (sheet, &picked), range, typed);
    let mut drawn = Drawn {
        grips: registry().ordered(table) && sheet.view.sorted_by.is_none(),
        editor,
        table,
        sheet,
        picked: &picked,
        marked: range,
        typed,
        icon_budget: icons::DECODES_PER_FRAME,
        pressed: None,
        name_rects: Vec::new(),
        ctx: ui.ctx().clone(),
    };
    let height = (ui.available_height() - foot).max(120.0);
    let shown = ui
        .allocate_ui(Vec2::new(ui.available_width(), height), |ui| {
            Grid {
                id: grid,
                names: &one,
                names_width: NAMES,
                columns: &of_grid,
                rows: sheet.rows.len(),
                marked: range,
                marked_names: &named,
                sorted: sorted.or((!rules::lists(table)).then_some((None, false))),
                sought_row: sought.map(|[row, _]| row),
                sought_column: added.or(sought.map(|[_, column]| column)),
            }
            .show(ui, &mut drawn)
        })
        .inner;
    let Drawn {
        pressed,
        name_rects,
        ..
    } = drawn;
    if sheet.rows.is_empty() {
        let none = if sheet.total == 0 {
            format!("No {} yet", title_of(table).to_lowercase())
        } else {
            "Nothing in it passes the filters".to_owned()
        };
        form::hint(ui, &none);
    }
    if let Some((from, to)) = controls::dropped_row(ui, grid.with("grips"), &name_rects) {
        rules::reorder(editor, table, from, to);
    }
    if rules::lists(table) {
        names::adder(editor, ui, table);
    }
    tell(editor, ui, (table, sheet), (&picked, range), &shown, probed);
    let free = keyboard_free(ui, grid);
    act(editor, ui, table, (sheet, &picked), shown.act);
    if let Some(pressed) = pressed {
        names::pressed(editor, table, sheet, pressed);
    }
    typed_over(editor, ui, table, (sheet, &picked), range, &shown);
    opened(editor, ui, table, (sheet, &picked), range, &shown);
    if free {
        keys(editor, ui, table, (sheet, &picked), range);
    }
    hold_keyboard(editor, ui, table, grid, shown.act.is_some());
    foot_line(editor, ui, table, (sheet, &picked), range);
}

const NAMES: f32 = 230.0;
const FOOT: f32 = 34.0;
const ADDER: f32 = 36.0;

fn place_of(
    sheet: &SheetShown,
    picked: &[SpreadsheetColumn],
    (row, column): &CellAt,
) -> Option<[usize; 2]> {
    let row = sheet.rows.iter().position(|known| known.key == *row)?;
    let column = picked.iter().position(|known| known.id == *column)?;
    Some([row, column])
}

/// Tells the landing and a probe where each cell in sight was drawn.
fn tell(
    editor: &mut Editor,
    ui: &Ui,
    (table, sheet): (&str, &SheetShown),
    (picked, range): (&[SpreadsheetColumn], Option<GridRange>),
    shown: &GridShown,
    probed: bool,
) {
    for (at, rect) in &shown.names {
        let row = &sheet.rows[*at];
        if !row.pointer.is_empty() {
            editor
                .form
                .landing
                .drawn(ui, &row.file, &row.pointer, *rect);
        }
    }
    for ([row, column], rect) in &shown.cells {
        let row = &sheet.rows[*row];
        let path = picked[*column].place_in(row);
        editor.form.landing.drawn(ui, &row.file, &path, *rect);
    }
    if !probed {
        return;
    }
    let mut cells = Vec::new();
    let typed = editor
        .views
        .spreadsheet
        .view_or_default(table)
        .typing
        .as_ref()
        .and_then(CellTyping::over)
        .map(str::to_owned);
    let typed = change_typed(editor, (sheet, picked), range, typed);
    let mut reads = Drawn {
        editor,
        table,
        sheet,
        picked,
        marked: range,
        typed,
        icon_budget: 0,
        pressed: None,
        name_rects: Vec::new(),
        ctx: ui.ctx().clone(),
        grips: false,
    };
    for ([row, column], rect) in &shown.cells {
        let cell = reads.cell(*row, *column);
        cells.push(ShownCell {
            row: sheet.rows[*row].key.clone(),
            column: picked[*column].id.clone(),
            text: cell.text,
            becomes: cell.becomes,
            inherited: cell.inherited,
            marked: range.is_some_and(|range| range.holds(*row, *column)),
            rect: rect.intersect(ui.clip_rect()),
        });
    }
    shown::table(ui.ctx(), |told: &mut ShownTable| {
        told.kind = table.to_owned();
        told.title = title_of(table);
        told.total = sheet.total;
        told.rows = sheet.rows.len();
        told.columns = shown
            .headings
            .iter()
            .map(|(at, rect)| (picked[*at].id.clone(), picked[*at].title.clone(), *rect))
            .collect();
        told.names = shown
            .names
            .iter()
            .map(|(at, rect)| {
                let row = &sheet.rows[*at];
                (row.key.clone(), row.name.clone(), *rect)
            })
            .collect();
        told.cells = cells;
        told.handle = shown.handle;
    });
}

fn act(
    editor: &mut Editor,
    ui: &Ui,
    table: &str,
    (sheet, picked): (&SheetShown, &[SpreadsheetColumn]),
    act: Option<GridAct>,
) {
    let Some(act) = act else {
        return;
    };
    let mut view = sheet.view.clone();
    let key_of = |[row, column]: [usize; 2]| {
        Some((
            sheet.rows.get(row)?.key.clone(),
            picked.get(column)?.id.clone(),
        ))
    };
    match act {
        GridAct::Sort(column) => {
            let id = column.map_or_else(|| rows::NAME.to_owned(), |at| picked[at].id.clone());
            let same = view.sorted_by.as_ref() == Some(&id);
            (view.sorted_by, view.descending) = match (same, view.descending) {
                (true, false) => (Some(id), true),
                (true, true) => (None, false),
                (false, _) => (Some(id), false),
            };
            save_view(editor, table, view);
        }
        GridAct::OpenHeading(column) => {
            if let ColumnSource::Formula(formula) = &picked[column].source {
                begin_formula(editor, table, Some(formula.text.clone()));
            }
        }
        GridAct::MoveColumn { from, to } => {
            let moved = view.columns.remove(from);
            view.columns.insert(to, moved);
            save_view(editor, table, view);
        }
        GridAct::Mark(range) => {
            let Some(marked) = key_of(range.from).zip(key_of(range.to)) else {
                return;
            };
            let settles = editor
                .views
                .spreadsheet
                .view_or_default(table)
                .marked
                .as_ref()
                != Some(&marked);
            if settles {
                commit(editor, table);
            }
            let state = editor.views.spreadsheet.view_or_default(table);
            state.names.clear();
            state.opened = None;
            select(editor, table, &sheet.rows[range.from[0]], &marked.0.1);
            editor.views.spreadsheet.view_or_default(table).marked = Some(marked);
            ui.ctx().request_repaint();
        }
        GridAct::Open(at) => {
            let Some(at) = key_of(at) else {
                return;
            };
            let state = editor.views.spreadsheet.view_or_default(table);
            state.marked = Some((at.clone(), at));
            open_marked(editor, table, None);
        }
        GridAct::Fill(row) => {
            if let Err(reason) = fill(editor, table, (sheet, picked), row) {
                editor.warn(reason);
            }
        }
        GridAct::PressName {
            row,
            toggled,
            extended,
            apart,
        } => editor.follow(LinkPress { apart }, |editor| {
            let marks = !apart;
            names::press(
                editor,
                table,
                sheet,
                row,
                (toggled && marks, extended && marks),
            );
        }),
    }
}

fn select(editor: &mut Editor, table: &str, row: &SpreadsheetRow, column: &str) {
    let parts = vec![sheet_part(column)];
    editor.select(RowSelection::parts(table, &row.file, parts));
}

/// Every marked cell that can be written, in the order drawn.
fn marked_cells<'s>(
    (sheet, picked): (&'s SheetShown, &'s [SpreadsheetColumn]),
    range: GridRange,
) -> Vec<(&'s SpreadsheetRow, &'s SpreadsheetColumn)> {
    let mut cells = Vec::new();
    for row in range.rows() {
        for column in range.columns() {
            if let (Some(row), Some(column)) = (sheet.rows.get(row), picked.get(column))
                && column.editable()
                && column.takes(row)
            {
                cells.push((row, column));
            }
        }
    }
    cells
}

/// Fills the marked cells' columns down to `row`, or up to it, with what they hold.
fn fill(
    editor: &mut Editor,
    table: &str,
    (sheet, picked): (&SheetShown, &[SpreadsheetColumn]),
    row: usize,
) -> Result<(), String> {
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some((from, to)) = state.marked.clone() else {
        return Ok(());
    };
    let corners = place_of(sheet, picked, &from).zip(place_of(sheet, picked, &to));
    let Some((from, to)) = corners else {
        return Ok(());
    };
    let range = GridRange { from, to };
    let (first, last) = (*range.rows().start(), *range.rows().end());
    let count = last - first + 1;
    let targets = if row > last {
        last + 1..row + 1
    } else {
        row..first
    };
    let mut writes = Vec::new();
    for target in targets.clone() {
        let source = first + (target + count * sheet.rows.len() - first) % count;
        for column in range.columns() {
            let column = &picked[column];
            if column.editable() {
                writes.push(CellWrite {
                    row: sheet.rows[target].clone(),
                    column: column.clone(),
                    value: column.get(&sheet.rows[source]).map(Cow::into_owned),
                });
            }
        }
    }
    let label = format!("Fill {}", words::counted(writes.len(), "cell"));
    typing::write(editor, table, &writes, label)?;
    let key = |row: usize, column: usize| (sheet.rows[row].key.clone(), picked[column].id.clone());
    let state = editor.views.spreadsheet.view_or_default(table);
    state.marked = Some((
        key(first.min(targets.start), *range.columns().start()),
        key(last.max(targets.end - 1), *range.columns().end()),
    ));
    Ok(())
}

/// Opens the first marked cell: the box its text is typed in, beginning with `typed`, or the editor
/// of what no text says. A yes or no is turned at once.
fn open_marked(editor: &mut Editor, table: &str, typed: Option<String>) {
    let Some(sheet) = sheet_of(editor, table) else {
        return;
    };
    let picked = sheet.picked();
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some((at, to)) = state.marked.clone() else {
        return;
    };
    let Some(from) = place_of(&sheet, &picked, &at) else {
        return;
    };
    let to = place_of(&sheet, &picked, &to).unwrap_or(from);
    let (row, column) = (&sheet.rows[from[0]], &picked[from[1]]);
    if let ColumnSource::Formula(formula) = &column.source {
        begin_formula(editor, table, Some(formula.text.clone()));
        return;
    }
    if column.id == USED_BY {
        state.opened = Some(OpenedCell::fresh(at));
        return;
    }
    if !column.editable() || !column.takes(row) {
        return;
    }
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let root = project.shapes.shape_of(table);
    let holds = column.holds(root);
    let text = column.text(project, root, row);
    let state = editor.views.spreadsheet.view_or_default(table);
    match (holds, typed) {
        (CellHolds::YesOrNo, None) => {
            let stands = column
                .get(row)
                .or(crate::schema::usual(&column.schema).map(Cow::Borrowed))
                .and_then(|held| held.as_bool())
                .unwrap_or_default();
            let range = GridRange { from, to };
            write_all(
                editor,
                table,
                (&sheet, &picked),
                range,
                Value::Bool(!stands),
            );
        }
        (CellHolds::Shaped | CellHolds::Stacks, _) | (CellHolds::Named, None) => {
            state.form = FormState::default();
            state.opened = Some(OpenedCell::fresh(at));
        }
        (_, typed) => {
            state.typing = Some(CellTyping {
                opened_with: typed.is_none().then(|| text.clone()),
                text: typed.unwrap_or(text),
                refused: None,
                reached: false,
            });
        }
    }
}

/// Writes `value` into every marked cell its column can hold it in.
fn write_all(
    editor: &mut Editor,
    table: &str,
    sheet: (&SheetShown, &[SpreadsheetColumn]),
    range: GridRange,
    value: Value,
) {
    let cells = marked_cells(sheet, range);
    let first = cells.first().map(|(_, column)| column.id.clone());
    let writes: Vec<CellWrite> = cells
        .into_iter()
        .filter(|(_, column)| Some(&column.id) == first.as_ref())
        .map(|(row, column)| CellWrite {
            row: row.clone(),
            column: column.clone(),
            value: Some(value.clone()),
        })
        .collect();
    let label = label_of(&writes);
    if let Err(reason) = typing::write(editor, table, &writes, label) {
        editor.warn(reason);
    }
}

fn label_of(writes: &[CellWrite]) -> String {
    match writes {
        [one] => format!("Edit {} of {}", one.column.title, one.row.name),
        many => {
            let column = many.first().map_or("", |write| write.column.title.as_str());
            let same = many.iter().all(|write| write.column.title == column);
            let count = words::counted(many.len(), if same { "row" } else { "cell" });
            if same {
                format!("Edit {column} of {count}")
            } else {
                format!("Edit {count}")
            }
        }
    }
}

/// Takes what is being typed for every marked cell, as one step: whether nothing is typed any more.
fn commit(editor: &mut Editor, table: &str) -> bool {
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some(mut typing) = state.typing.take() else {
        return true;
    };
    let Some(marked) = state.marked.clone() else {
        return true;
    };
    let Some(typed) = typing.over() else {
        return true;
    };
    match take_typed(editor, table, &marked, typed) {
        Ok(()) => true,
        Err(reason) => {
            typing.refused = Some(reason);
            typing.reached = false;
            editor.views.spreadsheet.view_or_default(table).typing = Some(typing);
            false
        }
    }
}

fn take_typed(
    editor: &mut Editor,
    table: &str,
    (from, to): &(CellAt, CellAt),
    text: &str,
) -> Result<(), String> {
    let Some(sheet) = sheet_of(editor, table) else {
        return Ok(());
    };
    let picked = sheet.picked();
    let corners = place_of(&sheet, &picked, from).zip(place_of(&sheet, &picked, to));
    let Some((from, to)) = corners else {
        return Ok(());
    };
    let Some(project) = editor.project.as_ref() else {
        return Ok(());
    };
    let root = project.shapes.shape_of(table);
    let cells = marked_cells((&sheet, &picked), GridRange { from, to });
    let passed = cells.iter().filter(|cell| typing::holds_no_number(cell));
    let passed = passed.count();
    let cells = typing::reached(project, cells, text);
    let mut writes = Vec::new();
    for (row, column) in cells {
        let value = typing::read_cell(project, root, (row, column), text)?;
        if value.as_ref() != column.get(row).as_deref() {
            writes.push(CellWrite {
                row: row.clone(),
                column: column.clone(),
                value,
            });
        }
    }
    if !writes.is_empty() {
        let label = label_of(&writes);
        typing::write(editor, table, &writes, label)?;
    }
    if is_relative(text)
        && let Some(passed) = hold_no_number(passed)
    {
        editor.tell(passed);
    }
    Ok(())
}

/// The box over the first marked cell while something is typed over them.
fn typed_over(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    (sheet, picked): (&SheetShown, &[SpreadsheetColumn]),
    range: Option<GridRange>,
    shown: &GridShown,
) {
    let Editor { views, project, .. } = editor;
    let state = views.spreadsheet.view_or_default(table);
    let Some(typing) = &mut state.typing else {
        return;
    };
    let Some((range, rect)) = range.and_then(|range| Some((range, shown.cell(range.from)?))) else {
        return;
    };
    let [row, column] = range.from;
    let cell = sheet.rows.get(row).zip(picked.get(column));
    let amount = cell.and_then(|(row, column)| match &column.source {
        ColumnSource::Amount(counted) => Some((project.as_ref()?, row, column, counted)),
        _ => None,
    });
    let least = if amount.is_some() {
        TYPED_EXPRESSION
    } else {
        TYPED
    };
    let width = rect.width().max(least);
    let past = (rect.left() + width + OPENED_CLEAR - ui.ctx().content_rect().right()).max(0.0);
    let room = Rect::from_min_size(
        rect.min - Vec2::new(past, 0.0),
        Vec2::new(width, rect.height()),
    );
    let id = egui::Id::new(("cell typed", table));
    let area = egui::Area::new(id.with("area"))
        .order(egui::Order::Middle)
        .fixed_pos(room.min)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_width(room.width());
            egui::Frame::new().fill(ui::ink::LIGHT).show(ui, |ui| {
                let Some((project, row, column, counted)) = amount else {
                    return InputField::new(&mut typing.text)
                        .id(id)
                        .width(room.width())
                        .show(ui);
                };
                let shape = (project.shapes.shape_of(table), &column.schema);
                let typed = (id, &mut typing.text, typing.refused.is_some());
                counted.typed_over(ui, project, shape, &row.value, typed)
            })
        });
    let field = area.inner.inner;
    if !std::mem::replace(&mut typing.reached, true) {
        field.request_focus();
        input::caret_to_end(ui.ctx(), id, &typing.text);
        return;
    }
    if field.changed() {
        typing.refused = None;
    }
    if let Some(refused) = typing.refused.clone() {
        egui::Area::new(id.with("refused"))
            .order(egui::Order::Middle)
            .fixed_pos(room.left_bottom() + Vec2::new(0.0, 2.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| field::refusal(ui, &refused));
            });
    }
    let (confirm, cancel, next) = ui.input(|input| {
        (
            EditorKey::Confirm.pressed(input),
            EditorKey::Cancel.pressed(input),
            EditorKey::NextCell.pressed(input),
        )
    });
    if cancel {
        editor.views.spreadsheet.view_or_default(table).typing = None;
    } else if (confirm || next || field.lost_focus()) && commit(editor, table) && next {
        step(editor, table, [1, 0], false);
    }
}

const TYPED: f32 = 90.0;
/// The least room of an expression typed over a cell, whose sign and mark stand beside it.
const TYPED_EXPRESSION: f32 = 280.0;

/// The editor of the opened cell, under it.
fn opened(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    (sheet, picked): (&SheetShown, &[SpreadsheetColumn]),
    range: Option<GridRange>,
    shown: &GridShown,
) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some(open) = &mut state.opened else {
        return;
    };
    let fresh = std::mem::take(&mut open.fresh);
    let was_list = open.is_list;
    let at = open.at.clone();
    let row = sheet.rows.iter().position(|row| row.key == at.0);
    let column = sheet.columns.iter().find(|column| column.id == at.1);
    let (Some(row), Some(column)) = (row, column) else {
        state.opened = None;
        return;
    };
    let cell = picked
        .iter()
        .position(|known| known.id == column.id)
        .and_then(|column| shown.cell([row, column]));
    let named = shown.names.iter().find(|(known, _)| *known == row);
    let Some(rect) = cell.or(named.map(|(_, rect)| *rect)) else {
        return;
    };
    let row = &sheet.rows[row];
    let pivot = if rect.bottom() + OPENED_ROOM > ui.ctx().content_rect().bottom() {
        (rect.left_top(), egui::Align2::LEFT_BOTTOM)
    } else {
        (rect.left_bottom(), egui::Align2::LEFT_TOP)
    };
    let window = ui.ctx().content_rect();
    let area = egui::Area::new(egui::Id::new(("cell opened", table)))
        .order(egui::Order::Middle)
        .constrain_to(window.shrink2(Vec2::new(OPENED_CLEAR, 0.0)))
        .pivot(pivot.1)
        .fixed_pos(pivot.0)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(OPENED);
                egui::ScrollArea::vertical()
                    .max_height(OPENED_ROOM)
                    // A window laid out at the height it had would never grow past it.
                    .min_scrolled_height(OPENED_ROOM)
                    .show(ui, |ui| {
                        edit_opened(editor, ui, table, (row, column), fresh)
                    })
                    .inner
            })
        });
    let listed = ui::menu::any_open(ui.ctx());
    let holds =
        (editor.project.as_ref()).map(|project| column.holds(project.shapes.shape_of(table)));
    // Each thing picked for a list of them is given its count next.
    let is_one = holds != Some(CellHolds::Stacks);
    if let Some(open) = &mut editor.views.spreadsheet.view_or_default(table).opened {
        open.is_list |= fresh && listed && is_one;
    }
    let edit = match area.inner.inner {
        CellEdit::Open if was_list && !listed => CellEdit::Cancelled,
        edit => edit,
    };
    let outside = !fresh
        && ui.input(|input| input.pointer.any_pressed())
        && ui
            .ctx()
            .pointer_interact_pos()
            .is_some_and(|at| !area.response.rect.contains(at))
        && !ui::menu::any_open(ui.ctx());
    match edit {
        CellEdit::Committed(value) => {
            let of_marked = range.filter(|range| {
                place_of(sheet, picked, &at).is_some_and(|[row, column]| range.holds(row, column))
            });
            match of_marked {
                Some(range) => write_all(editor, table, (sheet, picked), range, value),
                None => {
                    let write = [CellWrite {
                        row: row.clone(),
                        column: column.clone(),
                        value: Some(value).filter(|value| !value.is_null()),
                    }];
                    if let Err(reason) = typing::write(editor, table, &write, label_of(&write)) {
                        editor.warn(reason);
                    }
                }
            }
            if was_list || holds == Some(CellHolds::Named) {
                editor.views.spreadsheet.view_or_default(table).opened = None;
            }
        }
        CellEdit::Cancelled | CellEdit::Done => {
            editor.views.spreadsheet.view_or_default(table).opened = None;
        }
        CellEdit::Open if outside => {
            editor.views.spreadsheet.view_or_default(table).opened = None;
        }
        CellEdit::Open => {}
    }
}

const OPENED: f32 = 440.0;
const OPENED_ROOM: f32 = 360.0;
/// How far what opens over a cell stays from the sides of the window.
const OPENED_CLEAR: f32 = 8.0;

fn edit_opened(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    (row, column): (&SpreadsheetRow, &SpreadsheetColumn),
    fresh: bool,
) -> CellEdit {
    if column.id == USED_BY {
        return names::used_by(editor, ui, row);
    }
    let popup_open = ui::menu::any_open(ui.ctx());
    // Taken, or the table under it would answer the same key and let go of the cell.
    if !popup_open && ui.input_mut(|input| EditorKey::Cancel.consume(input)) {
        return CellEdit::Cancelled;
    }
    match column.cell {
        CellKind::Form => {}
        CellKind::Tune(field) => return cells::tune(editor, ui, row, field),
        CellKind::Look => return cells::look(editor, ui, row, column),
        CellKind::Pairs => return cells::pairs(editor, ui, row, column),
        CellKind::Worn => {
            if let ColumnSource::WornBy { body, .. } = &column.source
                && column.get(row).is_none()
            {
                return cells::begin_worn(editor, ui, body);
            }
        }
    }
    let Editor {
        project,
        shapes,
        views,
        ..
    } = editor;
    let Some(project) = project.as_ref() else {
        return CellEdit::Cancelled;
    };
    let root = shapes.shape_of(table);
    let held = crate::schema::non_null(root, &column.schema);
    let of_words = matches!(column.source, ColumnSource::HeldOrWorn)
        || column.holds(root) == CellHolds::Named
            && crate::schema::table_of(held).is_none()
            && crate::schema::row_or_word(root, held).is_none();
    if of_words {
        let words = paste::words_for(project, root, column);
        let held = column.get(row);
        let held = held.as_deref().and_then(Value::as_str);
        return pick_word(ui, &words, held);
    }
    let mut value = column.get(row).map_or(Value::Null, Cow::into_owned);
    let mut actions = Vec::new();
    let state = views.spreadsheet.view_or_default(table);
    let mut cx = FormCx::new(project, root, shapes, &mut state.form, &mut actions)
        .editing(table, Some(&row.file));
    // A look is a form of several fields, none of which is what the cell was opened for.
    cx.autofocus = fresh && !matches!(column.cell, CellKind::Worn);
    ui.label(face::small_faint(format!(
        "{} · {}",
        row.name, column.title
    )));
    let path = column.place_in(row);
    let changed = ui
        .push_id(("sheet-cell", &row.key, &column.id), |ui| {
            forms::value(ui, &mut cx, &column.schema, &mut value, &path)
        })
        .inner;
    if !actions.is_empty() {
        for action in actions {
            crate::row_form::act(editor, action, table, &row.file);
        }
        return CellEdit::Done;
    }
    if changed.is_some() {
        CellEdit::Committed(value)
    } else {
        CellEdit::Open
    }
}

/// The list of `words` to choose among, walked by the arrows.
fn pick_word(ui: &mut Ui, words: &[(String, String)], held: Option<&str>) -> CellEdit {
    let id = ui.id().with("word lit");
    let first = words
        .iter()
        .position(|(word, _)| Some(word.as_str()) == held);
    let mut lit: usize = ui
        .data(|data| data.get_temp(id))
        .or(first)
        .unwrap_or_default();
    if let Some([_, down]) = ui.input_mut(|input| EditorKey::Move.take_arrow(input)) {
        lit = lit
            .saturating_add_signed(down as isize)
            .min(words.len().saturating_sub(1));
    }
    let mut picked = None;
    for (index, (word, called)) in words.iter().enumerate() {
        let line = egui::Button::selectable(index == lit, face::body(called.as_str()))
            .min_size(Vec2::new(ui.available_width(), 0.0));
        if ui.add(line).clicked() {
            picked = Some(word.clone());
        }
    }
    if ui.input_mut(|input| EditorKey::Confirm.consume(input)) {
        picked = words.get(lit).map(|(word, _)| word.clone());
    }
    ui.data_mut(|data| match &picked {
        Some(_) => data.remove::<usize>(id),
        None => {
            data.insert_temp(id, lit);
        }
    });
    picked.map_or(CellEdit::Open, |word| {
        CellEdit::Committed(Value::String(word))
    })
}

/// Whether the keys pressed now are the table's to answer.
fn keyboard_free(ui: &Ui, grid: egui::Id) -> bool {
    ui.memory(|memory| memory.has_focus(grid)) && !ui::menu::any_open(ui.ctx())
}

/// Keeps the keyboard on the table while something in it is marked and nothing is typed, so the
/// arrows step through its cells: egui otherwise hands them to the first widget that takes focus. A
/// dialog takes the keyboard back.
fn hold_keyboard(editor: &mut Editor, ui: &Ui, table: &str, grid: egui::Id, claimed: bool) {
    ui.interact(
        Rect::from_min_size(ui.max_rect().min, Vec2::ZERO),
        grid,
        egui::Sense::focusable_noninteractive(),
    );
    let dialogs = !editor.dialogs.is_empty();
    let state = editor.views.spreadsheet.view_or_default(table);
    let marked = state.marked.is_some() || !state.names.is_empty();
    let typed = state.typing.is_some() || state.naming.is_some() || state.formula.is_some();
    ui.memory_mut(|memory| {
        if !marked || typed || dialogs {
            memory.surrender_focus(grid);
            return;
        }
        if claimed || memory.has_focus(grid) || memory.focused().is_none() {
            memory.request_focus(grid);
            memory.set_focus_lock_filter(
                grid,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        }
    });
}

fn step(editor: &mut Editor, table: &str, arrow: [i32; 2], extended: bool) {
    let Some(sheet) = sheet_of(editor, table) else {
        return;
    };
    let picked = sheet.picked();
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some((from, to)) = &state.marked else {
        return;
    };
    let corners = place_of(&sheet, &picked, from).zip(place_of(&sheet, &picked, to));
    let Some((from, to)) = corners else {
        return;
    };
    let size = [sheet.rows.len(), picked.len()];
    let moved = ui::grid::stepped(GridRange { from, to }, arrow, extended, size);
    let key = |[row, column]: [usize; 2]| (sheet.rows[row].key.clone(), picked[column].id.clone());
    state.marked = Some((key(moved.from), key(moved.to)));
    state.bring = true;
    select(
        editor,
        table,
        &sheet.rows[moved.from[0]],
        &picked[moved.from[1]].id,
    );
}

fn keys(
    editor: &mut Editor,
    ui: &Ui,
    table: &str,
    (sheet, picked): (&SheetShown, &[SpreadsheetColumn]),
    range: Option<GridRange>,
) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let asked = state.naming.is_some() || state.waiting.is_some();
    if state.typing.is_some() || state.opened.is_some() || asked {
        return;
    }
    if !state.names.is_empty() {
        names::keys(editor, ui, table, sheet);
        return;
    }
    let Some(range) = range else {
        return;
    };
    // By what was held as the arrow went down: on a slow frame it may be let go of by now.
    let walked = ui.input_mut(|input| {
        let extended = shifted_arrow(input).map(|arrow| (arrow, true));
        extended.or_else(|| Some((EditorKey::Move.take_arrow(input)?, false)))
    });
    if let Some((arrow, extended)) = walked {
        step(editor, table, arrow, extended);
        return;
    }
    let pressed = |key: EditorKey| ui.input_mut(|input| key.consume(input));
    if pressed(EditorKey::NextCell) {
        step(editor, table, [1, 0], false);
    } else if pressed(EditorKey::SelectAll) {
        editor.views.spreadsheet.view_or_default(table).marked = whole(sheet, picked);
    } else if pressed(EditorKey::Cancel) {
        editor.views.spreadsheet.view_or_default(table).marked = None;
    } else if pressed(EditorKey::Confirm) {
        open_marked(editor, table, None);
    } else if pressed(EditorKey::Rename) {
        names::begin(editor, table, &sheet.rows[range.from[0]].key);
    } else if pressed(EditorKey::Duplicate) {
        editor.tell("Type: it goes into every marked cell");
    } else if pressed(EditorKey::Delete) {
        if let Err(reason) = empty(editor, table, marked_cells((sheet, picked), range)) {
            editor.warn(reason);
        }
    } else if ui.input(|input| EditorKey::Copy.pressed(input)) {
        copy(editor, ui, table, (sheet, picked), range);
    } else if let Some(text) = ui.input(ui::keys::pasted) {
        let all = every_row(editor, table);
        if let Err(reason) = paste::paste(editor, table, (sheet, picked), &all, range, &text) {
            editor.warn(reason);
        }
    } else if let Some(text) = typed_now(ui) {
        open_marked(editor, table, Some(text));
    }
}

/// The first cell of the table and its last.
fn whole(sheet: &SheetShown, picked: &[SpreadsheetColumn]) -> Option<(CellAt, CellAt)> {
    let (first, last) = (picked.first()?.id.clone(), picked.last()?.id.clone());
    let (top, bottom) = (sheet.rows.first()?, sheet.rows.last()?);
    Some(((top.key.clone(), first), (bottom.key.clone(), last)))
}

/// The step an arrow held with the key that marks more takes.
fn shifted_arrow(input: &mut egui::InputState) -> Option<[i32; 2]> {
    use egui::{Key, Modifiers};
    const STEPS: [(Key, [i32; 2]); 4] = [
        (Key::ArrowLeft, [-1, 0]),
        (Key::ArrowRight, [1, 0]),
        (Key::ArrowUp, [0, -1]),
        (Key::ArrowDown, [0, 1]),
    ];
    STEPS
        .into_iter()
        .find(|(key, _)| input.consume_key(Modifiers::SHIFT, *key))
        .map(|(_, step)| step)
}

fn typed_now(ui: &Ui) -> Option<String> {
    ui.input(|input| {
        let held = input.modifiers.command || input.modifiers.ctrl;
        input.events.iter().find_map(|event| match event {
            egui::Event::Text(text) if !held && !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        })
    })
}

/// Every row there is, whatever the filters.
fn every_row(editor: &mut Editor, table: &str) -> Vec<SpreadsheetRow> {
    let view = view_of(editor, table);
    let open = TableView {
        filters: Vec::new(),
        ..view.clone()
    };
    if view.filters.is_empty() {
        return sheet_of(editor, table)
            .map(|sheet| Arc::unwrap_or_clone(sheet.rows))
            .unwrap_or_default();
    }
    save_view(editor, table, open);
    let rows = sheet_of(editor, table).map(|sheet| Arc::unwrap_or_clone(sheet.rows));
    save_view(editor, table, view);
    rows.unwrap_or_default()
}

fn copy(
    editor: &mut Editor,
    ui: &Ui,
    table: &str,
    (sheet, picked): (&SheetShown, &[SpreadsheetColumn]),
    range: GridRange,
) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let rows: Vec<&SpreadsheetRow> = sheet.rows[range.rows()].iter().collect();
    let columns: Vec<&SpreadsheetColumn> = picked[range.columns()].iter().collect();
    let clip = paste::copied(project, table, &rows, &columns);
    let (text, copied) = match paste::look_alone(&clip, &rows, &columns) {
        Some(look) => (look.text.clone(), Clipboard::Look(look)),
        None => (clip.text().to_owned(), Clipboard::Table(clip)),
    };
    ui.ctx().copy_text(text);
    look_paste::take(editor, copied);
    editor.tell(format!(
        "{} copied",
        words::counted(rows.len() * columns.len(), "cell")
    ));
}

/// Takes what `cells` hold away.
fn empty(
    editor: &mut Editor,
    table: &str,
    cells: Vec<(&SpreadsheetRow, &SpreadsheetColumn)>,
) -> Result<(), String> {
    let held = cells
        .into_iter()
        .filter(|(row, column)| column.get(row).is_some());
    let writes: Vec<CellWrite> = held
        .map(|(row, column)| CellWrite {
            row: row.clone(),
            column: column.clone(),
            value: None,
        })
        .collect();
    if writes.is_empty() {
        return Ok(());
    }
    let label = format!("Empty {}", words::counted(writes.len(), "cell"));
    typing::write(editor, table, &writes, label)
}

/// What is marked, in numbers, and the keys that take what is typed.
fn foot_line(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    sheet: (&SheetShown, &[SpreadsheetColumn]),
    range: Option<GridRange>,
) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let typed = state.typing.as_ref().and_then(CellTyping::over);
    let typed = typed.map(str::to_owned);
    let names = state.names.len();
    let (Some(project), Some(range)) = (editor.project.as_ref(), range) else {
        if names > 1 {
            names::foot(editor, ui, table);
        }
        return;
    };
    let root = project.shapes.shape_of(table);
    let cells = marked_cells(sheet, range);
    let numbers: Vec<f64> = cells
        .iter()
        .filter_map(|(row, column)| column.number(row))
        .collect();
    let mut said = format!("{} marked", cells.len());
    if let Some((low, high)) = span(&numbers).filter(|_| numbers.len() > 1) {
        let sum: f64 = numbers.iter().sum();
        let average = sum / numbers.len() as f64;
        said.push_str(&format!(
            " · sum {} · average {} · {} to {}",
            words::figure(two_places(sum)),
            words::figure(two_places(average)),
            words::figure(low),
            words::figure(high)
        ));
    }
    let mut reached = 0;
    if let Some(typed) = &typed {
        let cells = typing::reached(project, cells, typed);
        reached = cells.len();
        let becomes: Vec<f64> = cells
            .iter()
            .filter_map(|cell| typing::read_cell(project, root, *cell, typed).ok()?)
            .flat_map(|value| match value {
                Value::Array(ranks) => ranks,
                one => vec![one],
            })
            .filter_map(|number| number.as_f64())
            .collect();
        if let Some((low, high)) = span(&becomes) {
            let (least, most) = (words::figure(low), words::figure(high));
            if low < high {
                said.push_str(&format!(", becomes {least} to {most}"));
            } else {
                said.push_str(&format!(", becomes {least}"));
            }
        }
    }
    shown::table(ui.ctx(), |shown| shown.foot = Some(said.clone()));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ends::show(
            ui,
            &mut (),
            |_, ui| {
                ui.label(face::small_faint(said));
            },
            |_, ui| {
                if typed.is_some() {
                    let takes = match reached {
                        1 => "take it".to_owned(),
                        count => format!("take it for all {count}"),
                    };
                    controls::key_hint_text(ui, &EditorKey::Confirm.cap(), &takes);
                    controls::key_hint_text(
                        ui,
                        &EditorKey::Cancel.cap(),
                        "leave them as they were",
                    );
                }
            },
        );
    });
}

fn span(numbers: &[f64]) -> Option<(f64, f64)> {
    let low = numbers.iter().copied().reduce(f64::min)?;
    let high = numbers.iter().copied().reduce(f64::max)?;
    Some((low, high))
}

/// Opens the table of `table` on the rows whose value at `pointer`, or whose name where that is
/// none, is any of `values`.
pub(crate) fn open_narrowed(
    editor: &mut Editor,
    table: &str,
    pointer: Option<&str>,
    values: &[String],
) {
    let field = match pointer {
        Some(pointer) => column_at(editor, table, pointer),
        None => rows::NAME.to_owned(),
    };
    let test = match values {
        [_] => FilterTest::Is,
        _ => FilterTest::IsOneOf,
    };
    let mut view = view_of(editor, table);
    view.filters = vec![TableFilter {
        field,
        test,
        value: values.join(", "),
    }];
    save_view(editor, table, view);
    editor.open_page(EditorPage::Spreadsheet {
        table: table.to_owned(),
    });
}

/// Marks the cell of `column` in the row of `key`, or in the first there is, on the table of
/// `table`, which shows the column whatever its view does.
pub(crate) fn select_cell(editor: &mut Editor, table: &str, key: Option<&str>, column: String) {
    let first = || {
        let sheet = sheet_of(editor, table)?;
        Some(sheet.rows.first()?.key.clone())
    };
    let key = key.map(str::to_owned).or_else(first).unwrap_or_default();
    editor.select(RowSelection::parts(table, &key, vec![sheet_part(&column)]));
    let state = editor.views.spreadsheet.view_or_default(table);
    let at = (key, column.clone());
    state.marked = Some((at.clone(), at));
    state.names.clear();
    state.bring = true;
    state.sought = Some(column).filter(|column| !column.is_empty());
}

/// The column that shows what is at `pointer` of a row of `table`: the innermost there is.
pub(crate) fn column_at(editor: &mut Editor, table: &str, pointer: &str) -> String {
    let path = pointer.trim_start_matches('/').replace('/', ".");
    let Some(sheet) = sheet_of(editor, table) else {
        return path;
    };
    let mut at = path.as_str();
    loop {
        let shows = |column: &&SpreadsheetColumn| {
            column.id == at
                || matches!(column.source, ColumnSource::HeldOrWorn) && at == columns::SLOT
        };
        if let Some(column) = sheet.columns.iter().find(shows) {
            return column.id.clone();
        }
        match at.rfind('.') {
            Some(cut) => at = &at[..cut],
            None => return String::new(),
        }
    }
}

/// Begins one more row of the table of `table`.
pub(crate) fn new_row(editor: &mut Editor, table: &str) {
    if rules::lists(table) {
        names::begin_new(editor, table);
    } else {
        naming::begin_new(editor, table);
    }
}

/// Opens the cell of `column` in the row of `key` for editing.
pub(crate) fn edit_cell(editor: &mut Editor, table: &str, key: &str, column: String) {
    select_cell(editor, table, Some(key), column);
    open_marked(editor, table, None);
}

const SHEET_PART_PREFIX: &str = "#sheet/";

/// The part of a row selection that stands for the column `column` of a kind's table.
pub(crate) fn sheet_part(column: &str) -> String {
    format!("{SHEET_PART_PREFIX}{column}")
}

/// The page of the row at `path`, which a table lists.
fn page_of(path: &str) -> Option<EditorPage> {
    let table = table_of(path)?;
    registry()
        .shape_of(table)
        .map(|_| EditorPage::for_row(table, path))
}
