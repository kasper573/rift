//! The cells with an editor of their own: a sound's loudness on a slider, a shared look on the look
//! card, and the pairs of stances that make another.

use engine::core::audio::playback::SfxDef;
use engine::core::content::{ContentFile, FolderReader};
use engine::systems::actor::stance::{MadeOf, StanceId, StanceRow};
use engine::systems::actor::{BodyDef, LookDef};
use serde_json::Value;
use ui::egui::Ui;
use ui::{controls, form};

use super::CellEdit;
use super::columns::SpreadsheetColumn;
use super::rows::SpreadsheetRow;
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::project::{ContentEdit, Project};
use crate::row_form::tune::{self, SfxTuneField};
use crate::rules;
use crate::views::look::{self, LookEdit};
use crate::views::look_paste;

/// Written as it moves; confirming closes it.
pub(super) fn tune(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &SpreadsheetRow,
    field: &SfxTuneField,
) -> CellEdit {
    let Some(Ok(sound)) = editor.read::<SfxDef>(&row.key) else {
        return CellEdit::Cancelled;
    };
    let mut sound = (*sound).clone();
    if tune::scalar(ui, (field.of)(&mut sound), &field.range) {
        let label = format!("Edit {} of {}", field.name, editor.name_of(&row.key));
        editor.write_content_as(ContentEdit::new(label).merging(), &row.key, &sound);
    }
    if ui.input(|input| EditorKey::Confirm.pressed(input)) {
        CellEdit::Done
    } else {
        CellEdit::Open
    }
}

pub(super) fn look(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &SpreadsheetRow,
    column: &SpreadsheetColumn,
) -> CellEdit {
    let Editor { project, views, .. } = editor;
    let Some(project) = project.as_ref() else {
        return CellEdit::Cancelled;
    };
    let reader = project.reader();
    let held = column
        .get(row)
        .map(|value| reader.from_json::<LookDef>(value));
    let mut held = match held.transpose() {
        Ok(held) => held.unwrap_or_default(),
        Err(reason) => {
            form::hint(ui, &reason);
            return CellEdit::Open;
        }
    };
    match look::shared_card(ui, &mut views.look, project, &row.key, &mut held) {
        LookEdit::Changed => committed(&reader, &held),
        LookEdit::None | LookEdit::Share => CellEdit::Open,
    }
}

/// The look `value` holds, by its body and its clothes.
pub(super) fn said_look(project: &Project, value: &Value) -> Option<String> {
    look_paste::said(project, &project.reader().from_json(value).ok()?)
}

/// What is worn in the look `value` holds for one body.
pub(super) fn said_worn(project: &Project, value: &Value) -> Option<String> {
    look_paste::said_worn(project, &project.reader().from_json(value).ok()?)
}

/// What gives an item that shows nothing on the body at `body` a look for it.
pub(super) fn begin_worn(editor: &mut Editor, ui: &mut Ui, body: &str) -> CellEdit {
    let name = editor.name_of(body);
    form::hint(ui, &format!("Nothing of it is seen on {name}."));
    let begun = controls::button(ui, "+ Worn look").clicked();
    let Some(project) = editor.project.as_ref().filter(|_| begun) else {
        return CellEdit::Open;
    };
    let reader = project.reader();
    let look = reader.id_of::<BodyDef>(body).map(LookDef::of);
    look.map_or(CellEdit::Open, |look| committed(&reader, &look))
}

pub(super) fn pairs(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &SpreadsheetRow,
    column: &SpreadsheetColumn,
) -> CellEdit {
    let Some(project) = editor.project.as_ref() else {
        return CellEdit::Cancelled;
    };
    let reader = project.reader();
    let held = column.get(row).and_then(|value| pairs_in(&reader, value));
    let mut held = held.unwrap_or_default();
    let before = held.clone();
    let stances = Stances::of(project, &reader);
    let own = rules::row_of(&row.key).and_then(|(_, word)| reader.id_of::<StanceRow>(word));
    let parts = stances.parts(own);
    let mut dropped = None;
    for (index, pair) in held.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            for (place, part) in pair.iter_mut().enumerate() {
                if place == 1 {
                    ui.label("and");
                }
                controls::combo(("stance of a pair", &row.key, index, place))
                    .named(["Main hand's stance", "Off hand's stance"][place])
                    .selected_text(name_of(project, &reader, *part))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for stance in &parts {
                            let name = name_of(project, &reader, *stance);
                            ui.selectable_value(part, *stance, name);
                        }
                    });
            }
            if controls::remove(ui, "the pair").clicked() {
                dropped = Some(index);
            }
        });
    }
    if let Some(index) = dropped {
        held.remove(index);
    }
    let free = stances.free_pair(&parts, &held);
    let add = controls::button_if(ui, free.is_some(), "+ Pair");
    if let Some(pair) = free.filter(|_| add.clicked()) {
        held.push(pair);
    }
    if held == before {
        return CellEdit::Open;
    }
    match held.as_slice() {
        [] => CellEdit::Committed(Value::Null),
        [pair] => committed(&reader, &MadeOf::Pair(*pair)),
        _ => committed(&reader, &MadeOf::Pairs(held)),
    }
}

/// The pairs `value` holds, each by the names of its two stances.
pub(super) fn said_pairs(project: &Project, value: &Value) -> Option<String> {
    let reader = project.reader();
    let pairs = pairs_in(&reader, value)?;
    let said = pairs.iter().map(|[first, second]| {
        let [first, second] = [first, second].map(|id| name_of(project, &reader, *id));
        format!("{first} and {second}")
    });
    Some(said.collect::<Vec<_>>().join(" · "))
}

fn committed<T: serde::Serialize>(reader: &FolderReader, value: &T) -> CellEdit {
    reader
        .to_json(value)
        .map_or(CellEdit::Open, CellEdit::Committed)
}

fn pairs_in(reader: &FolderReader, value: &Value) -> Option<Vec<[StanceId; 2]>> {
    Some(match reader.from_json::<MadeOf>(value).ok()? {
        MadeOf::Pair(pair) => vec![pair],
        MadeOf::Pairs(pairs) => pairs,
    })
}

fn name_of(project: &Project, reader: &FolderReader, stance: StanceId) -> String {
    let word = reader.path_of(stance).unwrap_or_default();
    rules::name_of(project, StanceRow::TABLE, word)
}

/// The game's stances, each with the pairs that make it.
struct Stances(Vec<(StanceId, Vec<[StanceId; 2]>)>);

impl Stances {
    fn of(project: &Project, reader: &FolderReader) -> Stances {
        let ids = reader.paths_of::<StanceRow>().iter();
        let rows = ids.filter_map(|word| {
            let id = reader.id_of::<StanceRow>(word)?;
            Some((id, project.read_id(id)?.pairs().to_vec()))
        });
        Stances(rows.collect())
    }

    /// Those that can be one of a pair that makes `own`: only one no pair makes can.
    fn parts(&self, own: Option<StanceId>) -> Vec<StanceId> {
        let single = self.0.iter().filter(|(_, pairs)| pairs.is_empty());
        let single = single.map(|(id, _)| *id);
        single.filter(|id| Some(*id) != own).collect()
    }

    /// The first pair of `parts` that makes no stance yet, nor is in `held`.
    fn free_pair(&self, parts: &[StanceId], held: &[[StanceId; 2]]) -> Option<[StanceId; 2]> {
        let every = parts
            .iter()
            .flat_map(|first| parts.iter().map(|second| [*first, *second]));
        let taken = |pair: &[StanceId; 2]| self.0.iter().any(|(_, pairs)| pairs.contains(pair));
        every
            .into_iter()
            .find(|pair| !held.contains(pair) && !taken(pair))
    }
}
