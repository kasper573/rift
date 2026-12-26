//! Cells copied out of a table and pasted into one: rows found by their file and columns by their
//! headings, whatever the table is sorted or filtered by, and each name the game hasn't asked about
//! once before anything is written, as is each piece of a look the body it goes on lacks.

use std::collections::{HashMap, HashSet};

use engine::systems::actor::skeleton::{PieceGroupKey, PieceKey};
use engine::systems::actor::{BodyDef, LookDef};
use serde_json::Value;
use ui::dialog::{self, Answer};
use ui::egui::{self, Ui};
use ui::field::Choice;
use ui::grid::GridRange;
use ui::{controls, face, words};

use super::columns::{CellHolds, ColumnSource, SpreadsheetColumn};
use super::rows::{SheetShown, SpreadsheetRow};
use super::typing::{self, CellWrite, read_cell};
use crate::app::Editor;
use crate::clipboard::Clipboard;
use crate::does::AmountUnit;
use crate::forms::{FormCx, FormState, name_in, name_of_thing};
use crate::modal::CANCEL;
use crate::picker;
use crate::project::Project;
use crate::rules;
use crate::schema;
use crate::shown::{self, ShownPasteAnswer, ShownPastedName};
use crate::tabs::EditorPage;
use crate::views::look_paste::{self, LookClip, PastedOn};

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
pub(crate) enum PasteAnswer {
    Another(Value),
    LeftOut,
}

/// The names a paste was answered for: by the column of a table they were pasted in, or the body
/// that lacks them, and how they were written.
pub(crate) type PasteAnswers = HashMap<(String, String), PasteAnswer>;

/// A paste that waits for what to put for the names it can't find.
pub(super) struct WaitingPaste {
    cells: Vec<PastedCell>,
    unknown: Vec<UnknownName>,
    label: String,
    form: FormState,
    /// The pass it was asked in last: a page and a table shown side by side both ask.
    asked: Option<u64>,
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
    /// A whole look, to go on the body at `body`.
    Look {
        look: Value,
        body: String,
    },
}

struct UnknownName {
    asked: Asked,
    text: String,
    cells: usize,
}

/// What a name could be of.
enum Asked {
    Column(SpreadsheetColumn),
    /// A piece the body at `body` lacks, which hangs in `group` on the body it was copied off.
    Piece {
        body: String,
        group: Option<PieceGroupKey>,
    },
}

impl UnknownName {
    fn at(&self, table: &str) -> (String, String) {
        let asked = match &self.asked {
            Asked::Column(column) => in_column(table, column),
            Asked::Piece { body, .. } => body.clone(),
        };
        (asked, self.text.clone())
    }
}

fn in_column(table: &str, column: &SpreadsheetColumn) -> String {
    format!("{table}/{}", column.id)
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
            columns
                .map(|column| copied_of(project, row, column))
                .collect()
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

/// The value of a cell as a copy takes it: a look with all it takes from a shared one.
fn copied_of(project: &Project, row: &SpreadsheetRow, column: &SpreadsheetColumn) -> Option<Value> {
    let value = column.get(row)?;
    if !column.holds_look() {
        return Some(value.into_owned());
    }
    let reader = project.reader();
    let look = look_paste::whole(project, &reader.from_json(&value).ok()?)?;
    reader.to_json(&look).ok()
}

impl TableClip {
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// The look `clip` holds, where it is of the one cell of `rows` and `columns` and that holds one.
pub(super) fn look_alone(
    clip: &TableClip,
    rows: &[&SpreadsheetRow],
    columns: &[&SpreadsheetColumn],
) -> Option<LookClip> {
    let ([row], [column]) = (rows, columns) else {
        return None;
    };
    let look = clip.values.first()?.first()?.clone()?;
    column.holds_look().then(|| LookClip {
        from: row.key.clone(),
        text: clip.text.clone(),
        look,
    })
}

/// What a row is found by in a table elsewhere: its file, or for one of the rules its word.
fn place_of(table: &str, row: &SpreadsheetRow) -> String {
    match rules::row_of(&row.key).filter(|_| typing::is_rule(table)) {
        Some((_, word)) => word.to_owned(),
        None => row.key.clone(),
    }
}

/// Pastes `text` over the table of `table`, whose cells of `marked` are marked: written at once, or
/// waiting for what to put for the names it can't find. What was copied off one cell goes into
/// every one marked. Says why it can't be.
pub(super) fn paste(
    editor: &mut Editor,
    table: &str,
    (sheet, picked): (&SheetShown, &[SpreadsheetColumn]),
    all: &[SpreadsheetRow],
    marked: GridRange,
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
    let alone;
    let clip = match &editor.clipboard {
        Some(Clipboard::Table(clip)) => Some((clip.text.as_str(), clip.values.as_slice())),
        Some(Clipboard::Look(clip)) => {
            alone = [vec![Some(clip.look.clone())]];
            Some((clip.text.as_str(), alone.as_slice()))
        }
        _ => None,
    };
    let clip = clip.filter(|(said, _)| said.trim_end() == text.trim_end().replace("\r\n", "\n"));
    let first = [*marked.rows().start(), *marked.columns().start()];
    let headed = lines
        .first()
        .and_then(|line| line.first())
        .is_some_and(|first| first.trim().eq_ignore_ascii_case(FILE_HEADING));
    let targets = if headed {
        by_heading(table, sheet, all, &lines, picked.get(first[1]))?
    } else if let [line] = lines.as_slice()
        && line.len() == 1
    {
        let cells = super::marked_cells((sheet, picked), marked).into_iter();
        let everywhere = |(row, column)| Target {
            row,
            column,
            line: 0,
            cell: 0,
        };
        cells.map(everywhere).collect()
    } else {
        by_place(sheet, &lines, first)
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
        let kept = clip.and_then(|(_, values)| {
            let (line, cell) = if headed {
                (line - 1, cell - 1)
            } else {
                (line, cell)
            };
            values.get(line)?.get(cell)
        });
        if column.holds_look() && kept != Some(&None) {
            let look = kept.and_then(Option::as_ref);
            match look_for(project, root, (row, column), look, written) {
                Ok(Some(holds)) => cells.push(PastedCell {
                    row: row.clone(),
                    column: column.clone(),
                    holds,
                }),
                Ok(None) => {}
                Err(reason) => {
                    return Err(format!(
                        "Nothing was pasted. {} of {}: {reason}",
                        column.title, row.name
                    ));
                }
            }
            continue;
        }
        let fits = |value: &Value| {
            let held = schema::non_null(root, &column.schema);
            let of_words = matches!(
                column.source,
                ColumnSource::HeldOrWorn | ColumnSource::Unit(_)
            );
            of_words || schema::fits(root, held, value)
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
    let label = format!("Paste {}", said_of(project, &cells));
    begin(editor, table, cells, label)
}

/// Pastes the look of `clip` on each of the things of `table` at `keys`, or has it wait as any
/// paste does.
pub(crate) fn look(
    editor: &mut Editor,
    table: &str,
    keys: &[String],
    clip: &LookClip,
    on: &PastedOn,
) -> Result<(), String> {
    let all = super::every_row(editor, table);
    let sheet = super::sheet_of(editor, table).ok_or("no folder is open")?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let of = |column: &&SpreadsheetColumn| match (&column.source, on) {
        (ColumnSource::WornBy { body, .. }, PastedOn::WornBy(on)) => body == on,
        (_, PastedOn::WornBy(_)) => false,
        _ => column.holds_look(),
    };
    let column = sheet.columns.iter().find(of).ok_or("they have no look")?;
    let mut cells = Vec::new();
    for row in all.iter().filter(|row| keys.contains(&row.key)) {
        let own = match on {
            PastedOn::TheOwnBody => look_paste::own_body(project, &row.key),
            PastedOn::ItsBody | PastedOn::WornBy(_) => None,
        };
        cells.push(PastedCell {
            holds: look_onto(project, column, &clip.look, own)?,
            row: row.clone(),
            column: column.clone(),
        });
    }
    let from = editor.name_of(&clip.from);
    let onto = match keys {
        [one] => editor.name_of(one),
        several => EditorPage::title_of_several(table, several.len()),
    };
    begin(
        editor,
        table,
        cells,
        format!("Paste {from}'s look on {onto}"),
    )
}

/// Writes `cells` as one step called `label`, once every name in them that nothing goes by has an
/// answer.
fn begin(
    editor: &mut Editor,
    table: &str,
    cells: Vec<PastedCell>,
    label: String,
) -> Result<(), String> {
    let Some(project) = editor.project.as_ref() else {
        return Ok(());
    };
    let mut unknown: Vec<UnknownName> = Vec::new();
    for cell in &cells {
        for name in unknown_in(project, cell) {
            let at = name.at(table);
            match unknown.iter_mut().find(|known| known.at(table) == at) {
                Some(known) => known.cells += 1,
                None => unknown.push(name),
            }
        }
    }
    let waiting = WaitingPaste {
        cells,
        unknown,
        label,
        form: FormState::default(),
        asked: None,
    };
    if waiting.unknown.is_empty() {
        return write(editor, table, &waiting);
    }
    editor.views.spreadsheet.view_or_default(table).waiting = Some(waiting);
    Ok(())
}

fn unknown_in(project: &Project, cell: &PastedCell) -> Vec<UnknownName> {
    match &cell.holds {
        Pasted::Value(_) => Vec::new(),
        Pasted::Unknown(text) => vec![UnknownName {
            asked: Asked::Column(cell.column.clone()),
            text: text.clone(),
            cells: 1,
        }],
        Pasted::Look { look, body } => {
            let missing = look_paste::missing(project, look, body).into_iter();
            let asked = missing.map(|(piece, group)| UnknownName {
                asked: Asked::Piece {
                    body: body.clone(),
                    group,
                },
                text: piece.to_string(),
                cells: 1,
            });
            asked.collect()
        }
    }
}

/// What pasting `look`, or what `written` says of one, puts in a cell for looks: nothing where it
/// says what stands there.
fn look_for(
    project: &Project,
    root: &Value,
    (row, column): (&SpreadsheetRow, &SpreadsheetColumn),
    look: Option<&Value>,
    written: &str,
) -> Result<Option<Pasted>, String> {
    let named = look.filter(|look| {
        let look = project.reader().from_json::<LookDef>(look);
        look.is_ok_and(|look| look.body.is_some())
    });
    if let Some(look) = named {
        return look_onto(project, column, look, None).map(Some);
    }
    if written == column.text(project, root, row) {
        return Ok(None);
    }
    let ColumnSource::WornBy { body, .. } = &column.source else {
        let value = read_cell(project, root, (row, column), written)?;
        return Ok(Some(Pasted::Value(value)));
    };
    if written.is_empty() {
        return Ok(Some(Pasted::Value(None)));
    }
    let reader = project.reader();
    let pieces = written.split(',').map(|piece| PieceKey::new(piece.trim()));
    let look = LookDef {
        body: reader.id_of::<BodyDef>(body),
        wears: Some(pieces.collect()),
        ..LookDef::default()
    };
    let look = reader.to_json(&look)?;
    let body = body.clone();
    Ok(Some(Pasted::Look { look, body }))
}

/// `look`, a whole one, as a cell of `column` is to hold it: on the body the column is of, on `own`
/// where that is asked for, and else on its own.
fn look_onto(
    project: &Project,
    column: &SpreadsheetColumn,
    look: &Value,
    own: Option<String>,
) -> Result<Pasted, String> {
    let reader = project.reader();
    let mut look: LookDef = reader.from_json(look)?;
    let body = match &column.source {
        ColumnSource::WornBy { body, .. } => {
            // Something worn stands at its wearer's size.
            look.size = None;
            Some(body.clone())
        }
        _ => own.or_else(|| look_paste::body_in(project, &look)),
    };
    Ok(Pasted::Look {
        body: body.ok_or("the look has no body")?,
        look: reader.to_json(&look)?,
    })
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
    onto: Option<&'t SpreadsheetColumn>,
) -> Result<Vec<Target<'t>>, String> {
    let worn = |column: &SpreadsheetColumn| matches!(column.source, ColumnSource::WornBy { .. });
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
    // The looks of one body are pasted on another by marking its column.
    if let ([(_, column)], Some(onto)) = (columns.as_mut_slice(), onto)
        && worn(column)
        && worn(onto)
    {
        *column = onto;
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
    [first_row, first_column]: [usize; 2],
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

fn write(editor: &mut Editor, table: &str, paste: &WaitingPaste) -> Result<(), String> {
    let Some(project) = editor.project.as_ref() else {
        return Ok(());
    };
    let answers = &editor.views.paste_answers;
    let another = |asked: String, text: String| match answers.get(&(asked, text)) {
        Some(PasteAnswer::Another(value)) => Some(value.clone()),
        _ => None,
    };
    let mut writes = Vec::new();
    for cell in &paste.cells {
        let value = match &cell.holds {
            Pasted::Value(value) => value.clone(),
            Pasted::Unknown(text) => match another(in_column(table, &cell.column), text.clone()) {
                Some(value) => Some(value),
                None => continue,
            },
            Pasted::Look { look, body } => {
                let instead = |piece: &PieceKey| {
                    let piece = another(body.clone(), piece.to_string())?;
                    piece.as_str().map(PieceKey::new)
                };
                Some(look_paste::fitted(project, look, body, instead)?)
            }
        };
        writes.push(CellWrite {
            row: cell.row.clone(),
            column: cell.column.clone(),
            value,
        });
    }
    typing::write(editor, table, &writes, paste.label.clone())?;
    let said = counted(writes.len(), all_looks(&paste.cells));
    editor.tell_undoable(format!("{said} pasted"));
    Ok(())
}

fn all_looks(cells: &[PastedCell]) -> bool {
    let is_look = |cell: &PastedCell| matches!(cell.holds, Pasted::Look { .. });
    cells.iter().all(is_look)
}

fn counted(cells: usize, looks: bool) -> String {
    words::counted(cells, if looks { "look" } else { "cell" })
}

/// How many cells there are, and the body they all are for where each is what one shows.
fn said_of(project: &Project, cells: &[PastedCell]) -> String {
    let said = counted(cells.len(), all_looks(cells));
    let body_of = |cell: &PastedCell| match &cell.column.source {
        ColumnSource::WornBy { body, .. } => Some(body.clone()),
        _ => None,
    };
    let body = cells.first().and_then(body_of);
    let body = body.filter(|body| {
        cells
            .iter()
            .all(|cell| body_of(cell).as_ref() == Some(body))
    });
    match body {
        Some(body) => format!("{said} onto {}", name_of_thing(project, &body)),
        None => said,
    }
}

/// Asks what stands for each name the paste over the table of `table` can't find, while one waits.
pub(crate) fn ask(editor: &mut Editor, ui: &Ui, table: &str) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let pass = ui.ctx().cumulative_pass_nr();
    let Some(mut waiting) = state
        .waiting
        .take_if(|waiting| waiting.asked.replace(pass) != Some(pass))
    else {
        return;
    };
    let mut answers = std::mem::take(&mut editor.views.paste_answers);
    let mut answered = None;
    dialog::card(ui.ctx(), "paste", ASKED, |ui| {
        dialog::title(ui, &waiting.label);
        ui.label(unknown_said(editor, &waiting.unknown));
        ui.add_space(8.0);
        let WaitingPaste {
            unknown,
            form,
            cells,
            ..
        } = &mut waiting;
        let mut told = Vec::new();
        egui::Grid::new("answers")
            .num_columns(3)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                for name in unknown.iter() {
                    told.extend(one(editor, ui, (table, name), &mut answers, form));
                    ui.end_row();
                }
            });
        shown::paste_asked(ui.ctx(), told);
        ui.separator();
        let left_out = |cell: &&PastedCell| match &cell.holds {
            Pasted::Value(_) | Pasted::Look { .. } => false,
            Pasted::Unknown(text) => {
                let answer = answers.get(&(in_column(table, &cell.column), text.clone()));
                answer == Some(&PasteAnswer::LeftOut)
            }
        };
        let written: Vec<&PastedCell> = cells.iter().filter(|cell| !left_out(cell)).collect();
        let files: HashSet<&str> = written.iter().map(|cell| cell.row.file.as_str()).collect();
        ui.label(face::small_faint(format!(
            "Writes {} in {}, as one undo step.",
            counted(written.len(), all_looks(cells)),
            words::counted(files.len(), "file"),
        )));
        ui.add_space(8.0);
        let is_answered = |name: &UnknownName| answers.contains_key(&name.at(table));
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
    editor.views.paste_answers = answers;
    let state = editor.views.spreadsheet.view_or_default(table);
    match answered {
        Some(Answer::Confirm) => {
            if let Err(reason) = write(editor, table, &waiting) {
                editor.warn(reason);
            }
        }
        Some(Answer::Cancel) => {}
        None => state.waiting = Some(waiting),
    }
}

/// What is asked of the names of a paste nothing goes by.
fn unknown_said(editor: &mut Editor, unknown: &[UnknownName]) -> String {
    let of = |name: &UnknownName| match &name.asked {
        Asked::Piece { body, .. } => Some(body.clone()),
        Asked::Column(_) => None,
    };
    let body = unknown.first().and_then(of);
    if let Some(body) =
        body.filter(|body| unknown.iter().all(|name| of(name).as_ref() == Some(body)))
    {
        let name = editor.name_of(&body);
        return match unknown.len() {
            1 => format!(
                "{name} has no piece of this name. Pick one for it: it goes for every look that \
                 names it."
            ),
            count => format!(
                "{name} has no pieces of these {count} names. Pick one for each: it goes for every \
                 look that names it."
            ),
        };
    }
    let names = words::counted(unknown.len(), "name");
    let are = if unknown.len() == 1 {
        "isn't"
    } else {
        "aren't"
    };
    format!(
        "{names} in it {are} in the game. Pick what each stands for: it goes for every cell that \
         says it."
    )
}

fn one(
    editor: &Editor,
    ui: &mut Ui,
    (table, name): (&str, &UnknownName),
    answers: &mut PasteAnswers,
    form: &mut FormState,
) -> Option<ShownPastedName> {
    let project = editor.project.as_ref()?;
    let root = project.shapes.shape_of(table);
    let at = name.at(table);
    let (of, cells) = match &name.asked {
        Asked::Column(column) => (column.title.clone(), words::counted(name.cells, "cell")),
        Asked::Piece { body, .. } => (
            name_of_thing(project, body),
            words::counted(name.cells, "look"),
        ),
    };
    ui.vertical(|ui| {
        ui.set_width(NAMED);
        ui.label(face::bold(&name.text));
        ui.label(face::small_faint(format!("{of} · {cells}")));
    });
    if answers.get(&at) == Some(&PasteAnswer::LeftOut) {
        let again = ui
            .horizontal(|ui| {
                ui.label(face::secondary(format!("left out of {cells}")));
                controls::remove(ui, "Answer it again")
            })
            .inner;
        if again.clicked() {
            answers.remove(&at);
        }
        return Some(ShownPastedName {
            text: name.text.clone(),
            of,
            answer: Some(ShownPasteAnswer::LeftOut),
            answers: vec![again.rect],
        });
    }
    let mut held = match answers.get(&at) {
        Some(PasteAnswer::Another(value)) => value.clone(),
        _ => Value::Null,
    };
    let mut actions = Vec::new();
    let mut cx =
        FormCx::new(project, root, project.shapes, form, &mut actions).editing(table, None);
    let answered = ui.allocate_ui(egui::vec2(ANSWER, controls::CONTROL_HEIGHT), |ui| {
        ui.set_width(ANSWER);
        match &name.asked {
            Asked::Column(column) => pick(ui, &mut cx, column, &mut held, &name.text),
            Asked::Piece { body, group } => {
                let pieces = look_paste::standing_for(project, body, group.as_ref());
                let pieces = pieces.iter().map(ToString::to_string);
                let words = pieces.map(|piece| (piece.clone(), piece)).collect();
                pick_among(ui, words, &mut held, &name.text)
            }
        }
    });
    let answer = (!held.is_null()).then(|| match &name.asked {
        Asked::Column(column) => column.said(project, root, &held),
        Asked::Piece { .. } => held.as_str().unwrap_or_default().to_owned(),
    });
    if answered.inner {
        answers.insert(at.clone(), PasteAnswer::Another(held));
    }
    let leaves = controls::button(ui, "Leave it out");
    if leaves.clicked() {
        answers.insert(at, PasteAnswer::LeftOut);
    }
    Some(ShownPastedName {
        text: name.text.clone(),
        of,
        answer: answer.map(ShownPasteAnswer::Another),
        answers: vec![answered.response.rect, leaves.rect],
    })
}

const ASKED: f32 = 560.0;
const ANSWER: f32 = 240.0;
const NAMED: f32 = 170.0;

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
    pick_among(ui, words_for(cx.project, cx.root, column), held, asked)
}

/// One of `words`, each with what it is called, picked into `held`.
fn pick_among(ui: &mut Ui, words: Vec<(String, String)>, held: &mut Value, asked: &str) -> bool {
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
    let shown = at.map_or(ui::field::CHOOSE, |at| words[at].1.as_str());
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
    match column.source {
        ColumnSource::HeldOrWorn => return typing::places_worn(project, root),
        ColumnSource::Unit(_) => {
            let units = AmountUnit::ALL.iter();
            return units
                .map(|unit| (unit.word().to_owned(), unit.title().to_owned()))
                .collect();
        }
        _ => {}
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
