//! The page of several things marked together: their pictures and what can be done to all of them at
//! its head, and under it the fields of their kind, each edit reaching every one.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use ui::egui::{self, Rect, Ui, Vec2};
use ui::field::BACK_TO_INHERITED;
use ui::glyph::Mark;
use ui::{controls, ends, face, form, sheet, theme, words};

use super::{DoingList, act, in_a_box, modules, take_file, with_legend};
use crate::app::Editor;
use crate::forms::{
    self, AbsentPart, Added, AddedKind, FormAction, FormChange, FormCx, PageHeading, SeveralEdits,
    SeveralThings, name_of_thing, plain_pointer, put_at,
};
use crate::icons::{self, IconTone};
use crate::messages::MessagePlace;
use crate::project::ContentEdit;
use crate::rows::{duplicate_all, new_thing_into};
use crate::schema::SchemaKind;
use crate::shown::{self, ShownSeveral};
use crate::tabs::EditorPage;
use crate::views::{look_paste, spreadsheet};
use crate::{deletion, lists, schema};

/// The page of the things at `keys`, of `table`, or of different kinds where that is empty.
pub fn show_rows_tab(editor: &mut Editor, ui: &mut Ui, table: &str, keys: &[String]) {
    let edited = editor.shapes.table(table).is_some();
    head(editor, ui, table, keys, edited);
    if !edited {
        return;
    }
    spreadsheet::ask_pasted(editor, ui, table);
    let title = EditorPage::title_of_several(table, keys.len());
    with_legend(editor, ui, (&keys.join("\n"), &title), |editor, ui| {
        fields(editor, ui, table, keys);
    });
}

const PICTURE: f32 = 44.0;
const PICTURES: usize = 8;

fn head(editor: &mut Editor, ui: &mut Ui, table: &str, keys: &[String], edited: bool) {
    let title = EditorPage::title_of_several(table, keys.len());
    let reaches = match (edited, keys.len()) {
        (true, 2) => "An edit here reaches both.".to_owned(),
        (true, count) => format!("An edit here reaches all {}.", words::number(count)),
        (false, _) => "They have no value in common to edit.".to_owned(),
    };
    let ((), (delete, duplicate, paste_look)) = ui
        .horizontal(|ui| {
            ui.set_min_height(PICTURE);
            ends::show(
                ui,
                editor,
                |editor, ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for key in keys.iter().take(PICTURES) {
                        picture(editor, ui, key);
                    }
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(theme::strong(&title).size(20.0));
                        ui.label(face::small_faint(&reaches));
                    });
                },
                |editor, ui| {
                    let delete = controls::marked(ui, Mark::Cross, "Delete");
                    let duplicate = controls::marked(ui, Mark::Duplicate, "Duplicate");
                    let paste_look = look_paste::paste_on_all(editor, ui, table, keys);
                    (delete, duplicate, paste_look)
                },
            )
        })
        .inner;
    ui.add_space(8.0);
    shown::several(
        ui.ctx(),
        ShownSeveral {
            kind: edited.then(|| table.to_owned()),
            title: title.clone(),
            files: keys.to_vec(),
            delete: delete.rect,
            duplicate: duplicate.rect,
            paste_look,
        },
    );
    if delete.clicked() {
        deletion::delete(editor, keys.to_vec());
    }
    if duplicate.clicked() {
        duplicate_marked(editor, table, keys);
    }
}

/// Copies each of the things at `keys` as one step, the copies marked together after.
pub(crate) fn duplicate_marked(editor: &mut Editor, table: &str, keys: &[String]) {
    match duplicate_all(editor, keys) {
        Ok(copies) => {
            lists::show_moved(editor, &copies);
            let title = EditorPage::title_of_several(table, copies.len());
            editor.open_page(EditorPage::Rows {
                table: table.to_owned(),
                keys: copies,
            });
            editor.tell_undoable(format!("{title} made as copies of those marked"));
        }
        Err(error) => editor.warn(error),
    }
}

fn picture(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let name = editor.name_of(key);
    let Editor { project, form, .. } = editor;
    let Some(project) = project else {
        return;
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(PICTURE), egui::Sense::hover());
    ui.painter().rect(
        rect,
        controls::RADIUS,
        theme::CANVAS,
        egui::Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let mut budget = u32::MAX;
    match icons::picture(ui.ctx(), &mut form.thumbnails, project, key, &mut budget) {
        Some(picture) => picture.paint(ui.painter(), rect.shrink(4.0)),
        None => {
            let within = Rect::from_center_size(rect.center(), Vec2::splat(22.0));
            let icon = icons::of_file(&project.files.index(), key);
            icon.paint(ui.painter(), within, IconTone::Normal);
        }
    }
    response.on_hover_text(name);
}

/// What was done on the page of several things while it was drawn.
struct Done {
    changed: FormChange,
    edits: SeveralEdits,
    /// The form's values as they stand after.
    value: Value,
    actions: Vec<FormAction>,
}

fn fields(editor: &mut Editor, ui: &mut Ui, table: &str, keys: &[String]) {
    let shapes = editor.shapes;
    let root = shapes.shape_of(table);
    let Editor { project, form, .. } = editor;
    let Some(project) = project.as_ref() else {
        return;
    };
    let Some(several) = form.several(project, root, keys) else {
        form::hint(ui, "Shows once the files of each of them read");
        return;
    };
    let mut actions = Vec::new();
    let mut value = several.shown().clone();
    let mut changed = FormChange::default();
    let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
        .editing(table, None)
        .page_of_several(several.clone(), ui.available_width());
    ui.push_id(("several", table), |ui| {
        forms::error_line(ui, &mut cx, "");
        let list = DoingList::of(shapes, table);
        let hidden: Vec<&str> = list.map(DoingList::key).into_iter().collect();
        let absent = forms::fields(ui, &mut cx, root, &mut value, "", &hidden, &mut changed);
        if let Some(list) = list {
            changed |= does(ui, &mut cx, (list, table), &mut value);
        }
        changed |= adds(ui, &mut cx, (list, table), &several, &absent, &mut value);
    });
    if let Some(path) = &changed.0 {
        cx.reach_all(path, &value);
    }
    let edits = std::mem::take(&mut cx.edits);
    let done = Done {
        changed,
        edits,
        value,
        actions,
    };
    for said in std::mem::take(&mut editor.form.status) {
        editor.tell(said);
    }
    if let Some(refused) = editor.form.refused_undrawn() {
        editor.warn(refused);
    }
    settle(editor, table, &several, done);
}

/// What the things do: each module that any of them has, with how many have it.
fn does(
    ui: &mut Ui,
    cx: &mut FormCx,
    (list, table): (DoingList, &str),
    value: &mut Value,
) -> FormChange {
    let top = ui.cursor().min;
    sheet::section(ui, modules::HEADING);
    cx.state.headings.push(PageHeading {
        title: modules::HEADING.to_owned(),
        rect: Rect::from_min_size(top, Vec2::new(200.0, controls::CONTROL_HEIGHT)),
    });
    let pointer = list.pointer();
    let shapes = cx.shapes;
    let root = shapes.shape_of(table);
    let of_list = schema::non_null(root, schema::property(root, list.key()));
    let item = match schema::kind(root, of_list) {
        SchemaKind::Array(items) => Some(items),
        _ => None,
    };
    let (Some(item), Some(held)) = (
        item,
        value.pointer_mut(&pointer).and_then(Value::as_array_mut),
    ) else {
        form::hint(ui, "Nothing yet");
        return FormChange::default();
    };
    if held.is_empty() {
        form::hint(ui, "Nothing yet");
    }
    let variants = list.variants(shapes, table);
    forms::shared_rows(
        ui,
        cx,
        item,
        held,
        &pointer,
        &mut |ui, cx, module, path| match list {
            DoingList::Modules => modules::card_body(ui, cx, table, &variants, module, path),
            DoingList::Scripts => modules::script_body(ui, cx, table, module, path),
        },
    )
}

/// The button that gives all of them one thing more.
fn adds(
    ui: &mut Ui,
    cx: &mut FormCx,
    (list, table): (Option<DoingList>, &str),
    several: &Arc<SeveralThings>,
    absent: &[AbsentPart],
    value: &mut Value,
) -> FormChange {
    let kinds = list.map_or_else(Vec::new, |list| kinds_for(cx, (list, table), several));
    if absent.is_empty() && kinds.is_empty() {
        return FormChange::default();
    }
    ui.add_space(6.0);
    let button = controls::marked(ui, Mark::Plus, "Add");
    shown::thing(ui.ctx(), |thing| {
        thing.add = Some(button.rect).filter(|rect| ui.clip_rect().intersects(*rect));
    });
    forms::add_refused(ui, cx, &button, "");
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&button)
        .id(ui.id().with("add"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(forms::ADDS_WIDTH)
        .show(|ui| picked = forms::adds(ui, absent, &kinds));
    match picked {
        Some(Added::Part(index)) => forms::add_part(ui, cx, &button, absent, Some(index), value),
        Some(Added::Kind(index)) => {
            let Some((list, module)) =
                list.and_then(|list| Some((list, modules::fresh(cx, list, table, index)?)))
            else {
                return FormChange::default();
            };
            let takes = |&thing: &usize| {
                let held = held_by(several, thing, list);
                list.takes(table, held, &module)
            };
            let taking: Vec<usize> = (0..several.len()).filter(takes).collect();
            let kept = list.kept(&cx.project.reader(), module);
            let Ok(module) = kept else {
                return FormChange::default();
            };
            cx.append_to(&list.pointer(), &module, &taking);
            FormChange::at(&list.pointer())
        }
        None => FormChange::default(),
    }
}

/// The kinds of module that can be given to them, one blocked only where none of them can take it.
fn kinds_for(
    cx: &FormCx,
    (list, table): (DoingList, &str),
    several: &SeveralThings,
) -> Vec<AddedKind> {
    let mut kinds = modules::kinds(cx, list, table, &[]);
    for thing in 0..several.len() {
        let takes = modules::kinds(cx, list, table, held_by(several, thing, list));
        for (kind, own) in kinds.iter_mut().zip(takes) {
            kind.blocked = match thing {
                0 => own.blocked,
                _ => kind.blocked.and(own.blocked),
            };
        }
    }
    for (index, kind) in kinds.iter_mut().enumerate() {
        if modules::fresh(cx, list, table, index).is_none() {
            kind.blocked = Some("No script runs on them yet: make one on the page of one of them");
        }
    }
    kinds
}

fn held_by(several: &SeveralThings, thing: usize, list: DoingList) -> &[Value] {
    let held = several.value(thing).pointer(&list.pointer());
    held.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn settle(editor: &mut Editor, table: &str, several: &SeveralThings, done: Done) {
    let title = EditorPage::title_of_several(table, several.len());
    if done.changed.is_some() {
        write(editor, &title, several, &done);
    }
    for action in done.actions {
        match action {
            FormAction::BackToInherited { pointer } => {
                back_to_inherited(editor, &title, several, &pointer);
            }
            FormAction::NewRow {
                table: of,
                path,
                name,
            } => {
                let places = own_places(several, &plain_pointer(&path));
                if let Err(error) = new_thing_into(editor, &of, &name, &places) {
                    editor.warn(error);
                }
            }
            FormAction::TakeFile { kind, path } => {
                take_file(editor, kind, &own_places(several, &plain_pointer(&path)));
            }
            FormAction::PickPlace { .. }
            | FormAction::NewBase { .. }
            | FormAction::TakeStarters { .. }
            | FormAction::OpenThoseWith { .. }
            | FormAction::NewScriptModule
            | FormAction::LetChoose { .. }
            | FormAction::RenameValue { .. }
            | FormAction::RemoveValue(_)
            | FormAction::NewLetters { .. }
            | FormAction::OpenLetters(_)
            | FormAction::NewObjectScript { .. } => {}
            open @ (FormAction::OpenRow { .. } | FormAction::Hear(_)) => {
                act(editor, open, table, "");
            }
        }
    }
}

/// Where each of the things has what the form shows at `pointer`.
fn own_places(several: &SeveralThings, pointer: &str) -> Vec<(String, String)> {
    several
        .paths()
        .enumerate()
        .filter_map(|(thing, path)| Some((path.to_owned(), several.own_place(thing, pointer)?)))
        .collect()
}

/// Writes what was done to each of them as one step, and tells how much that was.
fn write(editor: &mut Editor, title: &str, several: &SeveralThings, done: &Done) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let pointer = done.changed.0.as_deref().unwrap_or_default();
    let adder = editor.form.take_adder(pointer);
    let field = schema::title(pointer.split('/').nth(1).unwrap_or_default());
    let mut edit = ContentEdit::new(format!("Edit {} of {title}", field.to_lowercase()));
    let paths: Vec<&str> = several.paths().collect();
    let mut values: BTreeMap<usize, Value> = BTreeMap::new();
    let mut changed: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for write in &done.edits.writes {
        let before = several.value(write.thing).pointer(&write.pointer);
        let said = change_said(project, &write.pointer, before, write.value.as_ref());
        changed.entry(write.thing).or_default().push(said);
        let value = values
            .entry(write.thing)
            .or_insert_with(|| several.value(write.thing).clone());
        put_at(value, &write.pointer, write.value.clone());
    }
    for (thing, value) in &values {
        edit.write_laid(project, paths[*thing], value);
    }
    let places: Vec<MessagePlace> = changed
        .into_iter()
        .map(|(thing, said)| MessagePlace {
            file: paths[thing].to_owned(),
            name: name_of_thing(project, paths[thing]),
            left: said.join(" · "),
            node: None,
        })
        .collect();
    let passed = passed_over(&done.edits);
    if edit.changes.is_empty() {
        if let Some(passed) = passed {
            editor.tell(format!("Nothing changed: {passed}"));
        }
        return;
    }
    if let Err(reason) = editor.try_apply(edit) {
        let refused = done.value.pointer(&plain_pointer(pointer));
        match (refused.and_then(in_a_box), adder) {
            (Some(text), _) => editor.form.refuse(pointer, text, reason),
            (None, Some(adder)) => editor.form.refuse_add(title.to_owned(), &adder, reason),
            (None, None) => {
                editor.form.refuse_pick(pointer, &reason);
                editor.warn(format!("{title}: refused · {reason}"));
            }
        }
        return;
    }
    let count = done.edits.writes.len();
    if count > 1 || passed.is_some() {
        let one = title_of_one(title, places.len());
        let mut said = format!("{} in {one}", words::counted(count, "value"));
        if let Some(passed) = passed {
            said.push_str(&format!(" · {passed}"));
        }
        editor.tell_changed(said, places);
    }
}

/// `title`, which counts several things, counting `count` of them.
fn title_of_one(title: &str, count: usize) -> String {
    let (_, kind) = title.split_once(' ').unwrap_or(("", title));
    match count {
        1 => format!("1 {}", words::singular(kind)),
        count => format!("{count} {kind}"),
    }
}

/// Which of the things the edit left as they were, and why.
fn passed_over(edits: &SeveralEdits) -> Option<String> {
    let following = match edits.following {
        0 => None,
        1 => Some("1 follows what it is based on".to_owned()),
        count => Some(format!("{count} follow what they are based on")),
    };
    let without = match edits.without_number {
        0 => None,
        1 => Some("1 holds no number".to_owned()),
        count => Some(format!("{count} hold no number")),
    };
    let said: Vec<String> = following.into_iter().chain(without).collect();
    (!said.is_empty()).then(|| said.join(" · "))
}

fn change_said(
    project: &crate::project::Project,
    pointer: &str,
    before: Option<&Value>,
    after: Option<&Value>,
) -> String {
    let field = pointer
        .rsplit('/')
        .find(|part| part.parse::<usize>().is_err())
        .unwrap_or_default();
    let field = schema::title(field).to_lowercase();
    let said = |value: &Value| match value {
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(yes) => Some(if *yes { "yes" } else { "no" }.to_owned()),
        Value::String(text) if engine::core::content::table_of(text).is_some() => {
            Some(name_of_thing(project, text))
        }
        Value::String(text) => Some(words::clip(text, 40)),
        _ => None,
    };
    match (before.and_then(said), after.map(said)) {
        (_, None) => format!("{field} taken off"),
        (Some(before), Some(Some(after))) => format!("{field} {before} → {after}"),
        (None, Some(Some(after))) => format!("{field} {after}"),
        (_, Some(None)) => format!("{field} changed"),
    }
}

fn back_to_inherited(editor: &mut Editor, title: &str, several: &SeveralThings, pointer: &str) {
    let Some(reader) = editor.reader() else {
        return;
    };
    let mut edit = ContentEdit::new(format!("{BACK_TO_INHERITED} in {title}"));
    for (path, own) in own_places(several, pointer) {
        if let Some(without) = reader.without(&path, &own) {
            edit.hold(&path, without);
        }
    }
    editor.apply(edit);
}
