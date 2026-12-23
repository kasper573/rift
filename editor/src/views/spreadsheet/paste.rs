//! Cells copied out of a table and pasted into one: rows found by their file and columns by their
//! headings, whatever the table is sorted or filtered by, and each name the game hasn't asked about
//! once before anything is written.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use ui::dialog::{self, Answer};
use ui::egui::{self, Ui};
use ui::field::Choice;
use ui::{controls, face, words};

use super::columns::{CellHolds, ColumnSource, SpreadsheetColumn};
use super::rows::{SheetShown, SpreadsheetRow};
use super::typing::{self, CellWrite, read_cell};
use crate::app::Editor;
use crate::clipboard::Clipboard;
use crate::forms::{FormCx, FormState, name_in};
use crate::modal::CANCEL;
use crate::picker;
use crate::project::Project;
use crate::rules;
use crate::schema;

/// The heading of the column that says which row a line is of.
const FILE_HEADING: &str = "File";

/// What was copied last out of a table: its text, and the value of every cell of it, which no text
/// says whole.
#[derive(Clone)]
pub struct TableClip {
    text: String,
    values: Vec<Vec<Option<Value>>>,
}

/// What stands for a name the game hasn't.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PasteAnswer {
    Another(Value),
    LeftOut,
}

/// The names a paste was answered for: by the column they were pasted in and how they were written.
pub(super) type PasteAnswers = HashMap<(String, String), PasteAnswer>;

/// A paste that waits for what to put for the names it can't find.
pub(super) struct WaitingPaste {
    cells: Vec<PastedCell>,
    unknown: Vec<UnknownName>,
    form: FormState,
}

struct PastedCell {
    row: SpreadsheetRow,
    column: SpreadsheetColumn,
    holds: Pasted,
}

enum Pasted {
    Value(Option<Value>),
    /// A name nothing goes by.
    Unknown(String),
}

struct UnknownName {
    column: SpreadsheetColumn,
    text: String,
    cells: usize,
}

/// The cells `picked` of the rows of `sheet` as a table elsewhere reads them, each row led by its
/// file and each column by its heading: one cell alone is only what it says.
pub(super) fn copied(
    project: &Project,
    table: &str,
    rows: &[&SpreadsheetRow],
    columns: &[&SpreadsheetColumn],
) -> TableClip {
    let root = project.shapes.shape_of(table);
    let said = |row: &SpreadsheetRow, column: &SpreadsheetColumn| {
        column.text(project, root, row).replace(['\t', '\n'], " ")
    };
    let values = rows
        .iter()
        .map(|row| {
            let columns = columns.iter();
            columns.map(|column| column.get(row).cloned()).collect()
        })
        .collect();
    if let ([row], [column]) = (rows, columns) {
        return TableClip {
            text: said(row, column),
            values,
        };
    }
    let heads = columns.iter().map(|column| column.title.clone());
    let heads: Vec<String> = std::iter::once(FILE_HEADING.to_owned())
        .chain(heads)
        .collect();
    let mut lines = vec![heads.join("\t")];
    for row in rows {
        let cells = columns.iter().map(|column| said(row, column));
        let cells: Vec<String> = std::iter::once(place_of(table, row)).chain(cells).collect();
        lines.push(cells.join("\t"));
    }
    TableClip {
        text: lines.join("\n"),
        values,
    }
}

impl TableClip {
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// What a row is found by in a table elsewhere: its file, or for one of the rules its word.
fn place_of(table: &str, row: &SpreadsheetRow) -> String {
    match rules::row_of(&row.key).filter(|_| typing::is_rule(table)) {
        Some((_, word)) => word.to_owned(),
        None => row.key.clone(),
    }
}

/// Pastes `text` over the table of `table`, whose cell at `at` is marked: written at once, or
/// waiting for what to put for the names it can't find. Says why it can't be.
pub(super) fn paste(
    editor: &mut Editor,
    table: &str,
    sheet: &SheetShown,
    all: &[SpreadsheetRow],
    at: (usize, usize),
    text: &str,
) -> Result<(), String> {
    let Some(project) = editor.project.as_ref() else {
        return Ok(());
    };
    let root = project.shapes.shape_of(table);
    let lines: Vec<Vec<&str>> = text
        .trim_end_matches(['\n', '\r'])
        .lines()
        .map(|line| line.split('\t').collect())
        .collect();
    let clip = match &editor.clipboard {
        Some(Clipboard::Table(clip)) => Some(clip),
        _ => None,
    };
    let clip = clip.filter(|clip| clip.text.trim_end() == text.trim_end().replace("\r\n", "\n"));
    let headed = lines
        .first()
        .and_then(|line| line.first())
        .is_some_and(|first| first.trim().eq_ignore_ascii_case(FILE_HEADING));
    let targets = if headed {
        by_heading(table, sheet, all, &lines)?
    } else {
        by_place(sheet, &lines, at)
    };
    let mut cells = Vec::new();
    for target in targets {
        let Target {
            row,
            column,
            line,
            cell,
        } = target;
        let written = lines[line][cell].trim();
        let kept = clip.and_then(|clip| {
            let (line, cell) = if headed {
                (line - 1, cell - 1)
            } else {
                (line, cell)
            };
            clip.values.get(line)?.get(cell)
        });
        let fits = |value: &Value| {
            let held = schema::non_null(root, &column.schema);
            matches!(column.source, ColumnSource::HeldOrWorn) || schema::fits(root, held, value)
        };
        let holds = match kept {
            Some(None) => Pasted::Value(None),
            Some(Some(value)) if fits(value) => Pasted::Value(Some(value.clone())),
            _ => match read_cell(project, root, (row, column), written) {
                Ok(value) => Pasted::Value(value),
                Err(_) if column.holds(root) == CellHolds::Named => {
                    Pasted::Unknown(written.to_owned())
                }
                Err(reason) => {
                    return Err(format!(
                        "Nothing was pasted. {} of {}: {reason}",
                        column.title, row.name
                    ));
                }
            },
        };
        cells.push(PastedCell {
            row: row.clone(),
            column: column.clone(),
            holds,
        });
    }
    if cells.is_empty() {
        return Err("Nothing there to paste into".to_owned());
    }
    let mut unknown: Vec<UnknownName> = Vec::new();
    for cell in &cells {
        let Pasted::Unknown(text) = &cell.holds else {
            continue;
        };
        let same =
            |known: &&mut UnknownName| known.column.id == cell.column.id && known.text == *text;
        match unknown.iter_mut().find(same) {
            Some(known) => known.cells += 1,
            None => unknown.push(UnknownName {
                column: cell.column.clone(),
                text: text.clone(),
                cells: 1,
            }),
        }
    }
    let waiting = WaitingPaste {
        cells,
        unknown,
        form: FormState::default(),
    };
    if waiting.unknown.is_empty() {
        return write(editor, table, waiting);
    }
    editor.views.spreadsheet.view_or_default(table).waiting = Some(waiting);
    Ok(())
}

struct Target<'t> {
    row: &'t SpreadsheetRow,
    column: &'t SpreadsheetColumn,
    line: usize,
    cell: usize,
}

fn by_heading<'t>(
    table: &str,
    sheet: &'t SheetShown,
    all: &'t [SpreadsheetRow],
    lines: &[Vec<&str>],
) -> Result<Vec<Target<'t>>, String> {
    let mut columns = Vec::new();
    for (cell, title) in lines[0].iter().enumerate().skip(1) {
        let title = title.trim();
        let same = |column: &&SpreadsheetColumn| column.title.eq_ignore_ascii_case(title);
        let found = sheet.columns.iter().find(same);
        let column =
            found.ok_or_else(|| format!("Nothing was pasted. No column is called “{title}”"))?;
        if column.editable() {
            columns.push((cell, column));
        }
    }
    let mut targets = Vec::new();
    for (line, cells) in lines.iter().enumerate().skip(1) {
        let place = cells[0].trim();
        let row = all.iter().find(|row| place_of(table, row) == place);
        let row = row.ok_or_else(|| {
            format!("Nothing was pasted. There is no “{place}”, and a paste makes none")
        })?;
        for (cell, column) in &columns {
            if *cell < cells.len() {
                targets.push(Target {
                    row,
                    column,
                    line,
                    cell: *cell,
                });
            }
        }
    }
    Ok(targets)
}

fn by_place<'t>(
    sheet: &'t SheetShown,
    lines: &[Vec<&str>],
    (first_row, first_column): (usize, usize),
) -> Vec<Target<'t>> {
    let picked = &sheet.view.columns;
    let column_at = |index: usize| {
        let id = picked.get(index)?;
        sheet.columns.iter().find(|column| column.id == *id)
    };
    let mut targets = Vec::new();
    for (line, cells) in lines.iter().enumerate() {
        let Some(row) = sheet.rows.get(first_row + line) else {
            break;
        };
        for cell in 0..cells.len() {
            let Some(column) = column_at(first_column + cell) else {
                break;
            };
            if column.editable() {
                targets.push(Target {
                    row,
                    column,
                    line,
                    cell,
                });
            }
        }
    }
    targets
}

fn write(editor: &mut Editor, table: &str, paste: WaitingPaste) -> Result<(), String> {
    let answers = &editor.views.spreadsheet.view_or_default(table).answers;
    let mut writes = Vec::new();
    for cell in paste.cells {
        let value = match cell.holds {
            Pasted::Value(value) => value,
            Pasted::Unknown(text) => match answers.get(&(cell.column.id.clone(), text)) {
                Some(PasteAnswer::Another(value)) => Some(value.clone()),
                _ => continue,
            },
        };
        writes.push(CellWrite {
            row: cell.row,
            column: cell.column,
            value,
        });
    }
    let said = words::counted(writes.len(), "cell");
    typing::write(editor, table, &writes, format!("Paste {said}"))?;
    editor.tell_undoable(format!("{said} pasted"));
    Ok(())
}

/// Asks what stands for each name the paste over the table of `table` can't find, while one waits.
pub(super) fn ask(editor: &mut Editor, ui: &Ui, table: &str) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some(mut waiting) = state.waiting.take() else {
        return;
    };
    let mut answers = std::mem::take(&mut state.answers);
    let mut answered = None;
    dialog::card(ui.ctx(), "paste", ASKED, |ui| {
        let cells = words::counted(waiting.cells.len(), "cell");
        dialog::title(ui, &format!("Paste {cells}"));
        let names = words::counted(waiting.unknown.len(), "name");
        let are = if waiting.unknown.len() == 1 {
            "isn't"
        } else {
            "aren't"
        };
        ui.label(format!(
            "{names} in it {are} in the game. Pick what each stands for: it goes for every cell \
             that says it."
        ));
        ui.add_space(8.0);
        let WaitingPaste {
            unknown,
            form,
            cells,
        } = &mut waiting;
        egui::Grid::new("answers")
            .num_columns(3)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                for name in unknown.iter() {
                    one(editor, ui, (table, name), &mut answers, form);
                    ui.end_row();
                }
            });
        ui.separator();
        let left_out = |cell: &&PastedCell| match &cell.holds {
            Pasted::Value(_) => false,
            Pasted::Unknown(text) => {
                let answer = answers.get(&(cell.column.id.clone(), text.clone()));
                answer == Some(&PasteAnswer::LeftOut)
            }
        };
        let written: Vec<&PastedCell> = cells.iter().filter(|cell| !left_out(cell)).collect();
        let files: HashSet<&str> = written.iter().map(|cell| cell.row.file.as_str()).collect();
        ui.label(face::small_faint(format!(
            "Writes {} in {}, as one undo step.",
            words::counted(written.len(), "cell"),
            words::counted(files.len(), "file"),
        )));
        ui.add_space(8.0);
        let is_answered =
            |name: &UnknownName| answers.contains_key(&(name.column.id.clone(), name.text.clone()));
        let left = unknown.iter().filter(|name| !is_answered(name)).count();
        let mut row = dialog::AnswerRow::new("Apply", CANCEL)
            .enabled(left == 0)
            .confirm_key(false);
        if left > 0 {
            let names = words::counted(left, "name");
            let have = if left == 1 { "has" } else { "have" };
            row = row.hint(format!("Nothing is written yet. {names} {have} no answer."));
        }
        answered = row.show(ui);
    });
    let state = editor.views.spreadsheet.view_or_default(table);
    state.answers = answers;
    match answered {
        Some(Answer::Confirm) => {
            if let Err(reason) = write(editor, table, waiting) {
                editor.warn(reason);
            }
        }
        Some(Answer::Cancel) => {}
        None => state.waiting = Some(waiting),
    }
}

fn one(
    editor: &Editor,
    ui: &mut Ui,
    (table, name): (&str, &UnknownName),
    answers: &mut PasteAnswers,
    form: &mut FormState,
) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let root = project.shapes.shape_of(table);
    let at = (name.column.id.clone(), name.text.clone());
    let cells = words::counted(name.cells, "cell");
    ui.vertical(|ui| {
        ui.label(face::bold(&name.text));
        ui.label(face::small_faint(format!(
            "{} · {cells}",
            name.column.title
        )));
    });
    if answers.get(&at) == Some(&PasteAnswer::LeftOut) {
        ui.horizontal(|ui| {
            ui.label(face::secondary(format!("left out of {cells}")));
            if controls::remove(ui, "Answer it again").clicked() {
                answers.remove(&at);
            }
        });
        return;
    }
    let mut held = match answers.get(&at) {
        Some(PasteAnswer::Another(value)) => value.clone(),
        _ => Value::Null,
    };
    let mut actions = Vec::new();
    let mut cx =
        FormCx::new(project, root, project.shapes, form, &mut actions).editing(table, None);
    let picked = ui
        .allocate_ui(egui::vec2(ANSWER, controls::CONTROL_HEIGHT), |ui| {
            ui.set_width(ANSWER);
            pick(ui, &mut cx, &name.column, &mut held, &name.text)
        })
        .inner;
    if picked {
        answers.insert(at.clone(), PasteAnswer::Another(held));
    }
    if controls::button(ui, "Leave it out").clicked() {
        answers.insert(at, PasteAnswer::LeftOut);
    }
}

const ASKED: f32 = 560.0;
const ANSWER: f32 = 240.0;

/// What a cell of `column` can name, picked into `held`.
fn pick(
    ui: &mut Ui,
    cx: &mut FormCx,
    column: &SpreadsheetColumn,
    held: &mut Value,
    asked: &str,
) -> bool {
    let schema = schema::non_null(cx.root, &column.schema);
    if let Some(table) = schema::table_of(schema)
        && !matches!(column.source, ColumnSource::HeldOrWorn)
    {
        let mut key = held.as_str().unwrap_or_default().to_owned();
        let picked = picker::row(ui, cx, table, &mut key, &format!("/{asked}"));
        if picked {
            *held = Value::String(key);
        }
        return picked;
    }
    let words = words_for(cx.project, cx.root, column);
    let choices: Vec<Choice> = words
        .iter()
        .map(|(_, called)| Choice {
            title: called,
            about: None,
        })
        .collect();
    let at = words
        .iter()
        .position(|(word, _)| held.as_str() == Some(word));
    let shown = at.map_or("Choose…", |at| words[at].1.as_str());
    let (_, picked) = ui
        .push_id(asked, |ui| {
            ui::field::dropdown(ui, asked, shown.into(), ANSWER, &choices, at)
        })
        .inner;
    if let Some(picked) = picked {
        *held = Value::String(words[picked].0.clone());
    }
    picked.is_some()
}

/// The words a cell of `column` can hold, each with what it is called.
pub(super) fn words_for(
    project: &Project,
    root: &Value,
    column: &SpreadsheetColumn,
) -> Vec<(String, String)> {
    if let ColumnSource::HeldOrWorn = column.source {
        return typing::places_worn(project, root);
    }
    let schema = schema::non_null(root, &column.schema);
    if let Some((table, words)) = schema::row_or_word(root, schema) {
        let reader = project.reader();
        let rows = reader.scope().paths_named(table).iter();
        let rows = rows.map(|key| (key.clone(), name_in(project, table, key)));
        return words.into_iter().chain(rows).collect();
    }
    schema::words_of(root, schema)
        .into_iter()
        .map(|(word, _)| {
            let called = schema::called(root, schema, &word);
            (word, called)
        })
        .collect()
}
