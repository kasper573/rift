//! The names a table's rows lead with: pressed to open or rename what they are, marked to copy or
//! delete, and for a table of the rules carried to another place, added and taken away.

use ui::egui::{self, Rect, Sense, Ui, UiBuilder, Vec2};
use ui::glyph::{self, Mark};
use ui::input::{self, InputField};
use ui::{controls, face, field, link, list_row, panel, theme, words};

use super::rows::{SheetShown, SpreadsheetRow};
use super::{CellEdit, Drawn, OpenedCell, page_of};
use crate::app::Editor;
use crate::deletion;
use crate::icons::{self, IconTone, PictureTexture};
use crate::keymap::EditorKey;
use crate::lists;
use crate::naming;
use crate::project::ContentEdit;
use crate::row_form::usages;
use crate::rules;
use crate::search::{self, WrittenText};
use crate::shown;
use crate::tabs::EditorPage;

/// The name of a row being typed: of one there is, or of a new one at the end.
pub(crate) struct RowNaming {
    key: Option<String>,
    text: String,
    refused: Option<String>,
    reached: bool,
}

/// What a mark on a row's name was pressed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NamePress {
    Delete(usize),
    Picture(usize),
}

/// The texts of the game a row's old name is still written in.
pub(super) struct AlsoWritten {
    old: String,
    new: String,
    texts: Vec<(WrittenText, bool)>,
}

const PICTURE: f32 = 22.0;

/// Draws the name of the row at `row` in `rect`, and gives it.
pub(super) fn show(drawn: &mut Drawn, ui: &mut Ui, row: usize, rect: Rect) -> String {
    let at = &drawn.sheet.rows[row];
    let mut left = rect;
    drawn.name_rects.push((row, rect));
    if drawn.grips {
        let grips = egui::Id::new(("spreadsheet-grid", drawn.table)).with("grips");
        let mut grip = ui.new_child(UiBuilder::new().max_rect(rect));
        controls::drag_handle(&mut grip, grips, row);
        left.min.x += 20.0;
    }
    let listed = rules::lists(drawn.table);
    let pictured = !listed || rules::pictured(drawn.table);
    if pictured {
        let picture = Rect::from_center_size(
            egui::pos2(left.left() + PICTURE / 2.0, rect.center().y),
            Vec2::splat(PICTURE),
        );
        paint_picture(drawn, ui, at, picture);
        if listed {
            let id = ui.id().with(("picture", &at.key));
            let response = ui.interact(picture, id, Sense::click());
            response.widget_info(|| {
                let said = format!("Pick the picture of {}", at.name);
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, said)
            });
            if response.clicked() {
                drawn.pressed = Some(NamePress::Picture(row));
            }
        }
        left.min.x += PICTURE + 8.0;
    }
    let state = drawn.editor.views.spreadsheet.view_or_default(drawn.table);
    let named = state
        .naming
        .as_ref()
        .is_some_and(|naming| naming.key.as_ref() == Some(&at.key));
    if named {
        let mut within = ui.new_child(UiBuilder::new().max_rect(left));
        name_box(drawn.editor, &mut within, drawn.table);
        return at.name.clone();
    }
    let over = ui
        .ctx()
        .pointer_hover_pos()
        .is_some_and(|pointer| rect.contains(pointer));
    let marked = state.names.contains(&at.key)
        || drawn
            .marked
            .is_some_and(|marked| marked.rows().contains(&row));
    if listed && (over || marked) {
        let place = Rect::from_center_size(
            egui::pos2(rect.right() - 12.0, rect.center().y),
            Vec2::splat(18.0),
        );
        left.max.x -= 24.0;
        let mut cross = ui.new_child(UiBuilder::new().max_rect(place));
        let said = format!("Delete {}", at.name);
        if glyph::button(&mut cross, Mark::Cross, 16.0, ui::ink::INK3, &said).clicked() {
            drawn.pressed = Some(NamePress::Delete(row));
        }
    }
    ui::paint::text_within(
        &ui.painter_at(rect),
        egui::pos2(left.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        &at.name,
        face::TextRole::Body.font_id(),
        ui::ink::INK,
        left.width(),
    );
    at.name.clone()
}

fn paint_picture(drawn: &mut Drawn, ui: &Ui, row: &SpreadsheetRow, rect: Rect) {
    match picture_of(drawn, row) {
        Some(picture) => picture.paint(ui.painter(), rect),
        None => {
            icons::of_table(drawn.table).paint(ui.painter(), rect.shrink(3.0), IconTone::Normal)
        }
    }
}

/// The picture of the thing `row` is, once it is decoded.
pub(super) fn picture_of(drawn: &mut Drawn, row: &SpreadsheetRow) -> Option<PictureTexture> {
    let Editor { project, form, .. } = &mut *drawn.editor;
    let project = project.as_ref()?;
    let path = if row.pointer.is_empty() {
        Some(row.key.as_str())
    } else {
        rules::picture_in(drawn.table, &row.value)
    };
    icons::picture(
        &drawn.ctx,
        &mut form.thumbnails,
        project,
        path?,
        &mut drawn.icon_budget,
    )
}

/// The box a row's name is typed in.
fn name_box(editor: &mut Editor, ui: &mut Ui, table: &str) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some(mut naming) = state.naming.take() else {
        return;
    };
    let id = egui::Id::new(("row name typed", table));
    let field = InputField::new(&mut naming.text)
        .id(id)
        .hint("Its name")
        .width(ui.available_width().min(NAME))
        .show(ui);
    if !std::mem::replace(&mut naming.reached, true) {
        field.request_focus();
        input::select_all(ui.ctx(), id, &naming.text);
        editor.views.spreadsheet.view_or_default(table).naming = Some(naming);
        return;
    }
    if field.changed() {
        naming.refused = None;
    }
    let (confirm, cancel) = ui.input(|input| {
        (
            EditorKey::Confirm.pressed(input),
            EditorKey::Cancel.pressed(input),
        )
    });
    let left = field.lost_focus();
    if left && cancel {
        return;
    }
    if left && naming.text.trim().is_empty() {
        return;
    }
    if left {
        match settle(editor, table, &naming) {
            Ok(()) => return,
            Err(reason) if confirm => {
                naming.refused = Some(reason);
                naming.reached = false;
            }
            Err(reason) => {
                editor.warn(reason);
                return;
            }
        }
    }
    if let Some(refused) = &naming.refused {
        egui::Area::new(id.with("refused"))
            .order(egui::Order::Middle)
            .fixed_pos(field.rect.left_bottom() + Vec2::new(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| field::refusal(ui, refused));
            });
    }
    editor.views.spreadsheet.view_or_default(table).naming = Some(naming);
}

const NAME: f32 = 260.0;

fn settle(editor: &mut Editor, table: &str, naming: &RowNaming) -> Result<(), String> {
    let name = naming.text.trim();
    let Some(key) = &naming.key else {
        let path = rules::add(editor, table, name)?;
        super::select_cell(editor, table, Some(&path), String::new());
        return Ok(());
    };
    if !rules::lists(table) {
        crate::rows::rename(editor, key, name)?;
        return Ok(());
    }
    let old = editor.project.as_ref().map(|project| {
        let word = rules::row_of(key).map_or("", |(_, word)| word);
        rules::name_of(project, table, word)
    });
    let Some(old) = old.filter(|old| old != name) else {
        return Ok(());
    };
    let (table, key, name) = (table.to_owned(), key.to_owned(), name.to_owned());
    editor.act_when_settled(format!("Renaming {old}"), move |editor| {
        rename_row(editor, (&table, &key), (old, name))
    })
}

fn rename_row(
    editor: &mut Editor,
    (table, key): (&str, &str),
    (old, new): (String, String),
) -> Result<(), String> {
    rules::rename(editor, key, &new)?;
    let texts = editor
        .project
        .as_ref()
        .map(|project| search::texts_holding(project, &old))
        .unwrap_or_default();
    let written = AlsoWritten {
        new,
        old,
        texts: texts.into_iter().map(|text| (text, false)).collect(),
    };
    let state = editor.views.spreadsheet.view_or_default(table);
    state.written = Some(written).filter(|written| !written.texts.is_empty());
    Ok(())
}

/// Puts the name of the row at `key` up for typing.
pub(super) fn begin(editor: &mut Editor, table: &str, key: &str) {
    if !rules::lists(table) {
        naming::begin(editor, key);
        return;
    }
    let Some((_, word)) = rules::row_of(key) else {
        return;
    };
    let name = editor
        .project
        .as_ref()
        .map(|project| rules::name_of(project, table, word));
    editor.views.spreadsheet.view_or_default(table).naming = Some(RowNaming {
        key: Some(key.to_owned()),
        text: name.unwrap_or_default(),
        refused: None,
        reached: false,
    });
}

/// Puts the name of a new row of the rules up for typing, at the end of its table.
pub(crate) fn begin_new(editor: &mut Editor, table: &str) {
    editor.views.spreadsheet.view_or_default(table).naming = Some(RowNaming {
        key: None,
        text: String::new(),
        refused: None,
        reached: false,
    });
}

/// What adds a row at the end of a table of the rules: it asks for its name.
pub(super) fn adder(editor: &mut Editor, ui: &mut Ui, table: &str) {
    ui.add_space(4.0);
    let state = editor.views.spreadsheet.view_or_default(table);
    let new = state
        .naming
        .as_ref()
        .is_some_and(|naming| naming.key.is_none());
    if new {
        name_box(editor, ui, table);
        return;
    }
    let add = list_row::adder(ui, true, &words::capitalised(&rules::one(table)));
    shown::table(ui.ctx(), |shown| shown.new = Some(add.rect));
    if add.clicked() {
        begin_new(editor, table);
    }
}

pub(super) fn press(
    editor: &mut Editor,
    table: &str,
    sheet: &SheetShown,
    row: usize,
    (toggled, extended): (bool, bool),
) {
    let key = sheet.rows[row].key.clone();
    let state = editor.views.spreadsheet.view_or_default(table);
    if toggled {
        state.marked = None;
        match state.names.iter().position(|known| *known == key) {
            Some(at) => {
                state.names.remove(at);
            }
            None => state.names.push(key),
        }
    } else if extended {
        let first = state.names.first().cloned().or_else(|| {
            let (from, _) = state.marked.as_ref()?;
            Some(from.0.clone())
        });
        let first = first.and_then(|first| sheet.rows.iter().position(|row| row.key == first));
        let first = first.unwrap_or(row);
        let between = &sheet.rows[first.min(row)..=first.max(row)];
        state.names = between.iter().map(|row| row.key.clone()).collect();
        if first > row {
            state.names.reverse();
        }
        state.marked = None;
    } else if rules::lists(table) {
        begin(editor, table, &key);
    } else if let Some(page) = page_of(&key) {
        editor.open_page(page);
    }
}

pub(super) fn pressed(editor: &mut Editor, table: &str, sheet: &SheetShown, press: NamePress) {
    match press {
        NamePress::Delete(row) => deletion::delete(editor, vec![sheet.rows[row].key.clone()]),
        NamePress::Picture(row) => {
            let at = (sheet.rows[row].key.clone(), rules::PICTURE.to_owned());
            let state = editor.views.spreadsheet.view_or_default(table);
            state.opened = Some(OpenedCell::fresh(at));
        }
    }
}

/// The keys that act on the things whose names are marked.
pub(super) fn keys(editor: &mut Editor, ui: &Ui, table: &str, sheet: &SheetShown) {
    let marked = editor
        .views
        .spreadsheet
        .view_or_default(table)
        .names
        .clone();
    let pressed = |key: EditorKey| ui.input_mut(|input| key.consume(input));
    if pressed(EditorKey::SelectAll) {
        editor.views.spreadsheet.view_or_default(table).names =
            sheet.rows.iter().map(|row| row.key.clone()).collect();
    } else if pressed(EditorKey::Cancel) {
        editor
            .views
            .spreadsheet
            .view_or_default(table)
            .names
            .clear();
    } else if pressed(EditorKey::Delete) {
        editor
            .views
            .spreadsheet
            .view_or_default(table)
            .names
            .clear();
        deletion::delete(editor, marked);
    } else if pressed(EditorKey::Rename) {
        if let [one] = marked.as_slice() {
            begin(editor, table, one);
        }
    } else if pressed(EditorKey::Duplicate) {
        let copied = if rules::lists(table) {
            rules::duplicate(editor, &marked)
        } else {
            crate::rows::duplicate_all(editor, &marked)
        };
        match copied {
            Ok(copies) => {
                let said = words::counted(copies.len(), &lists::one_of_kind(table));
                editor.views.spreadsheet.view_or_default(table).names = copies;
                editor.tell_undoable(format!("{said} made as copies of those marked"));
            }
            Err(error) => editor.warn(error),
        }
    } else if pressed(EditorKey::Confirm)
        && let [one] = marked.as_slice()
        && let Some(row) = sheet.rows.iter().position(|row| row.key == *one)
    {
        press(editor, table, sheet, row, (false, false));
    }
}

/// What can be done with the things whose names are marked.
pub(super) fn foot(editor: &mut Editor, ui: &mut Ui, table: &str) {
    let marked = editor
        .views
        .spreadsheet
        .view_or_default(table)
        .names
        .clone();
    let count = words::counted(marked.len(), &lists::one_of_kind(table));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(face::small_faint(format!("{count} marked")));
        if !rules::lists(table)
            && let Some(press) = link::pressed(&controls::button(ui, "Edit them as one"))
        {
            let table = table.to_owned();
            let several = EditorPage::Rows {
                table,
                keys: marked,
            };
            editor.follow(press, |editor| editor.open_page(several));
        }
        controls::key_hint_text(ui, &EditorKey::Duplicate.cap(), "copy them");
        controls::key_hint_text(ui, &EditorKey::Delete.cap(), "delete them");
    });
}

/// The places that name the row, each opened by a press.
pub(super) fn used_by(editor: &mut Editor, ui: &mut Ui, row: &SpreadsheetRow) -> CellEdit {
    if ui.input_mut(|input| EditorKey::Cancel.consume(input)) {
        return CellEdit::Cancelled;
    }
    if usages::places(editor, ui, &row.key) {
        CellEdit::Done
    } else {
        CellEdit::Open
    }
}

/// The card of the texts that still have the old name of the row renamed last.
pub(super) fn also_written(editor: &mut Editor, ui: &mut Ui, table: &str) {
    let state = editor.views.spreadsheet.view_or_default(table);
    let Some(mut written) = state.written.take() else {
        return;
    };
    let (mut change, mut close) = (false, false);
    let mut told = Vec::new();
    panel::tile(false).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                glyph::show(ui, Mark::Search, 16.0, ui::ink::INK2);
                let texts = words::counted(written.texts.len(), "text");
                let said = format!("{} is also written in {texts}", written.old);
                ui.label(theme::strong(said));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = controls::remove(ui, "Leave the texts as they are").clicked();
                });
            });
            let old = written.old.to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(TEXTS)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let mut divided = false;
                    for (text, on) in &mut written.texts {
                        if !text.whole && !std::mem::replace(&mut divided, true) {
                            ui::form::divider(ui, "as part of a word");
                        }
                        let line = ui.horizontal(|ui| {
                            let tick = controls::tick(ui, &text.text, on);
                            ui.add(egui::Label::new(marked_in(&text.text, &old)).truncate());
                            ui.label(face::small_faint(&text.of));
                            tick.rect
                        });
                        told.push((text.text.clone(), *on, line.inner));
                    }
                });
            ui.horizontal(|ui| {
                let ticked = written.texts.iter().filter(|(_, on)| *on).count();
                let button = ui
                    .add_enabled_ui(ticked > 0, |ui| controls::button(ui, "Change the ticked"))
                    .inner;
                change = button.clicked();
                let all = written.texts.len();
                ui.label(face::small_faint(format!("{ticked} of {all} ticked")));
                shown::table(ui.ctx(), |shown| shown.change_ticked = Some(button.rect));
            });
        });
    });
    shown::table(ui.ctx(), |shown| shown.also_written = told);
    ui.add_space(10.0);
    if change {
        let ticked = written.texts.iter().filter(|(_, on)| *on);
        let ticked: Vec<&WrittenText> = ticked.map(|(text, _)| text).collect();
        if let Err(reason) = rewrite(editor, &ticked, &written.old, &written.new) {
            editor.warn(reason);
        } else {
            written.texts.retain(|(_, on)| !on);
        }
    }
    if !close && !written.texts.is_empty() {
        editor.views.spreadsheet.view_or_default(table).written = Some(written);
    }
}

const TEXTS: f32 = 220.0;

/// `text` with every place it has `old` in it set strong.
fn marked_in(text: &str, old: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let plain = face::TextRole::Body.format(ui::ink::INK2);
    let strong = face::TextRole::Button.format(ui::ink::INK);
    let mut from = 0;
    for (at, found) in search::places_of(text, old) {
        job.append(&text[from..at], 0.0, plain.clone());
        job.append(&text[at..at + found], 0.0, strong.clone());
        from = at + found;
    }
    job.append(&text[from..], 0.0, plain);
    job
}

fn rewrite(
    editor: &mut Editor,
    texts: &[&WrittenText],
    old: &str,
    new: &str,
) -> Result<(), String> {
    let Some(project) = editor.project.as_ref() else {
        return Ok(());
    };
    let count = words::counted(texts.len(), "text");
    let mut edit = ContentEdit::new(format!("Write {new} for {old} in {count}"));
    for text in texts {
        edit.update_json(&project.files, &text.file, |json| {
            let held = json.pointer_mut(&text.pointer)?;
            let changed = search::written_anew(held.as_str()?, old, new);
            *held = serde_json::Value::String(changed);
            Some(())
        });
    }
    editor.try_apply(edit)?;
    editor.tell_undoable(format!("{new} is written for {old} in {count}"));
    Ok(())
}
