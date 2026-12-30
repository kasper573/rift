//! The parameters of a routine and of a command: a table with a line for each, which holds its name,
//! what it takes and what it is where nothing is said for it.

use std::sync::LazyLock;

use engine::core::content::{ContentFile, locate, serial};
use engine::core::script::{Ask, RoutineDef, Takes, VariableType};
use engine::systems::command::{CommandInputDef, TerminalCommandDef};
use engine::{field, field_name};
use schemars::schema_for;
use serde_json::{Map, Value};
use ui::draft::{self, drafted};
use ui::egui::{self, Rect, Ui};
use ui::field::Choice;
use ui::input::InputField;
use ui::list_row::{self, ListRow, RowMarks};
use ui::{controls, face, field};

use super::lists::{ListEdit, name_error, row_keys};
use super::{FormChange, FormCx, cells, error_line, plain_pointer, values};
use crate::keymap::EditorKey;
use crate::picker;
use crate::rows;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownList, ShownListRow};

const TAKES: &str = field_name!(Ask, takes);
const DEFAULT: &str = field_name!(Ask, default);
const NAME: &str = field_name!(CommandInputDef, name);
const OPTIONAL: &str = field_name!(CommandInputDef, optional);

/// The parameters the page has at `path`, where it is of a thing that has some and they stand there.
pub(super) fn shown(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &Value,
    value: &mut Value,
    path: &str,
) -> Option<FormChange> {
    if cx.several.is_some() || plain_pointer(path) != path {
        return None;
    }
    let of = match cx.row_table.as_deref()? {
        RoutineDef::TABLE if path == field!(RoutineDef, asks) => Of::Routine,
        TerminalCommandDef::TABLE if path == field!(TerminalCommandDef, inputs) => Of::Command,
        _ => return None,
    };
    let (SchemaKind::Map(one) | SchemaKind::Array(one)) = schema::kind(cx.root, shape) else {
        return None;
    };
    let one = schema::resolve(cx.root, one);
    let table = ParameterTable {
        of,
        one,
        columns: Columns::within(ui.available_width(), of),
    };
    Some(match of {
        Of::Routine => table.of_routine(ui, cx, value, path),
        Of::Command => table.of_command(ui, cx, value, path),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Routine,
    /// Its parameters stand in the order they are typed in, and what is left out is a plain value.
    Command,
}

struct ParameterTable<'a> {
    of: Of,
    /// The shape of one parameter.
    one: &'a Value,
    columns: Columns,
}

/// How wide each column stands, the same whatever its rows hold.
#[derive(Clone, Copy)]
struct Columns {
    grip: f32,
    name: f32,
    takes: f32,
    optional: f32,
    default: f32,
}

const GAP: f32 = 8.0;
const GRIP: f32 = 18.0;
const CROSS: f32 = 20.0;
const NAMED: f32 = 190.0;
const LEAST_NAMED: f32 = 84.0;
const MOST_DEFAULT: f32 = 320.0;

impl Columns {
    fn within(room: f32, of: Of) -> Columns {
        let (grip, optional) = match of {
            Of::Routine => (0.0, 0.0),
            Of::Command => (GRIP, field::YES_OR_NO),
        };
        let gaps = GAP * if of == Of::Command { 5.0 } else { 3.0 };
        let left = room - grip - optional - CROSS - gaps;
        let named = (left * 0.3).clamp(LEAST_NAMED, NAMED);
        Columns {
            grip,
            name: named,
            takes: named,
            optional,
            default: (left - 2.0 * named).clamp(LEAST_NAMED, MOST_DEFAULT),
        }
    }
}

/// One line of the table as it is drawn.
struct Row<'p> {
    at: &'p str,
    index: usize,
    count: usize,
    list: egui::Id,
    name: &'p str,
}

/// What became of a line as it was drawn.
#[derive(Default)]
struct RowDone {
    changed: FormChange,
    renamed: Option<String>,
    edit: Option<ListEdit>,
    rect: Option<Rect>,
    marks: RowMarks,
}

impl ParameterTable<'_> {
    fn of_routine(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        value: &mut Value,
        path: &str,
    ) -> FormChange {
        let mut held = value.as_object().cloned().unwrap_or_default();
        let mut entries: Vec<(String, Value)> = held.into_iter().collect();
        let taken: Vec<String> = entries.iter().map(|(name, _)| name.clone()).collect();
        let list = ui.id().with(("list", path));
        let mut changed = FormChange::default();
        let mut told = Vec::new();
        let mut removed = None;
        self.titles(ui, cx, entries.len());
        for (index, (name, entry)) in entries.iter_mut().enumerate() {
            let at = format!("{path}/{}", locate::escape(name));
            let row = Row {
                at: &at,
                index,
                count: taken.len(),
                list,
                name: &taken[index],
            };
            let done = self.row(ui, cx, &row, entry);
            told.push(told_of(ui, &row, &done));
            changed |= done.changed;
            if let Some(typed) = done.renamed {
                let error = name_error(&at);
                if taken.contains(&typed) {
                    (cx.state.errors).insert(error, format!("{typed} is already in it"));
                } else {
                    cx.state.errors.remove(&error);
                    *name = typed;
                    changed = FormChange::at(path);
                }
            }
            if let Some(ListEdit::Remove(gone)) = done.edit {
                removed = Some(gone);
            }
        }
        if let Some(gone) = removed {
            entries.remove(gone);
            cx.rows_changed();
            changed = FormChange::at(path);
        }
        let (adder, added) = self.adder(ui, cx, path, &taken);
        if let Some(name) = added {
            let fresh = schema::template(cx.root, self.one, cx.nearby_new_row());
            entries.push((name, fresh));
            cx.state.adding_at(path, path);
            changed = FormChange::at(path);
        }
        tell(ui, cx, path, told, adder);
        held = entries.into_iter().collect();
        *value = Value::Object(held);
        changed
    }

    fn of_command(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        value: &mut Value,
        path: &str,
    ) -> FormChange {
        let mut entries = value.as_array().cloned().unwrap_or_default();
        let named = |entry: &Value| {
            let name = entry.get(NAME).and_then(Value::as_str);
            name.unwrap_or_default().to_owned()
        };
        let taken: Vec<String> = entries.iter().map(named).collect();
        let list = ui.id().with(("list", path));
        let mut changed = FormChange::default();
        let mut told = Vec::new();
        let mut drawn = Vec::new();
        let mut edit = None;
        self.titles(ui, cx, entries.len());
        for (index, entry) in entries.iter_mut().enumerate() {
            let at = format!("{path}/{index}");
            let row = Row {
                at: &at,
                index,
                count: taken.len(),
                list,
                name: &taken[index],
            };
            let done = self.row(ui, cx, &row, entry);
            told.push(told_of(ui, &row, &done));
            drawn.extend(done.rect.map(|rect| (index, rect)));
            changed |= done.changed;
            edit = edit.or(done.edit);
            if let Some(typed) = done.renamed
                && let Some(entry) = entry.as_object_mut()
            {
                entry.insert(NAME.to_owned(), Value::String(typed));
                changed = FormChange::at(&format!("{at}/{NAME}"));
            }
        }
        if let Some((from, to)) = controls::dropped_row(ui, list, &drawn) {
            edit = Some(ListEdit::Move(from, to));
        }
        if let Some(edit) = edit {
            let at_hand = edit.make(&mut entries, |_| None);
            list_row::mark(ui, list, at_hand);
            cx.rows_changed();
            changed = FormChange::at(path);
        }
        let (adder, added) = self.adder(ui, cx, path, &taken);
        if let Some(name) = added {
            let mut fresh = schema::template(cx.root, self.one, cx.nearby_new_row());
            if let Some(fresh) = fresh.as_object_mut() {
                fresh.insert(NAME.to_owned(), Value::String(name));
            }
            entries.push(fresh);
            cx.state.adding_at(path, path);
            changed = FormChange::at(path);
        }
        tell(ui, cx, path, told, adder);
        *value = Value::Array(entries);
        changed
    }

    fn titles(&self, ui: &mut Ui, cx: &FormCx, count: usize) {
        if count == 0 {
            return;
        }
        let Columns {
            grip,
            name,
            takes,
            optional,
            ..
        } = self.columns;
        let default = schema::property(self.one, DEFAULT);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            if self.grips(count) {
                ui.allocate_space(egui::vec2(grip, 0.0));
            }
            titled(ui, "Name", name);
            titled(ui, "Type", takes);
            if self.of == Of::Command {
                titled(ui, "Optional", optional);
            }
            let title = ui.label(face::small_faint("Default"));
            if let Some(said) = super::explanation(cx.root, default) {
                title.on_hover_text(said);
            }
        });
    }

    /// Whether the rows can be carried, their order being the one they are typed in.
    fn grips(&self, count: usize) -> bool {
        self.of == Of::Command && count > 1
    }

    fn row(&self, ui: &mut Ui, cx: &mut FormCx, row: &Row, entry: &mut Value) -> RowDone {
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let mut done = RowDone::default();
        let Some(held) = entry.as_object_mut() else {
            return done;
        };
        let name = if row.name.is_empty() {
            format!("Parameter {}", row.index + 1)
        } else {
            row.name.to_owned()
        };
        cx.named = Some((row.at.to_owned(), name.clone()));
        let as_row = ListRow {
            list: row.list,
            index: row.index,
            name: &name,
            ordered: self.grips(row.count),
            copies: false,
            kept: None,
        };
        let id = row.list.with(row.index);
        let line_of = ui.available_rect_before_wrap();
        let line_of = Rect::from_min_size(
            line_of.min,
            egui::vec2(line_of.width(), controls::CONTROL_HEIGHT),
        );
        // Laid under what the row holds, so a press on a box within it is the box's.
        let itself = ui.interact(line_of, id, egui::Sense::click());
        let line = ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            if self.grips(row.count) {
                let grip = controls::drag_handle(ui, row.list, row.index);
                if grip.clicked() || grip.drag_started() {
                    list_row::focus(ui, row.list, row.index);
                }
                done.marks.grip = Some(grip.rect);
            }
            done.renamed = self.name(ui, cx, row, held);
            column(ui, self.columns.takes, |ui| {
                let before = held.get(TAKES).cloned();
                let takes = (TAKES, schema::property(self.one, TAKES));
                let required = schema::required(self.one).contains(&TAKES);
                done.changed |= cells::one(ui, cx, takes, required, held, row.at);
                if held.get(TAKES) != before.as_ref() {
                    held.remove(DEFAULT);
                }
            });
            if self.of == Of::Command {
                column(ui, self.columns.optional, |ui| {
                    done.changed |= self.optional(ui, cx, row, held);
                });
            }
            column(ui, self.columns.default, |ui| {
                if self.of == Of::Routine || is_optional(held) {
                    done.changed |= self.default(ui, cx, row, held);
                }
            });
            let cross =
                controls::on_box_line(ui, |ui| controls::remove(ui, &format!("Remove {name}")));
            done.marks.remove = Some(cross.inner.rect);
            if cross.inner.clicked() {
                done.edit = Some(ListEdit::Remove(row.index));
            }
        });
        for part in [NAME, TAKES, OPTIONAL, DEFAULT] {
            error_line(ui, cx, &format!("{}/{part}", row.at));
        }
        error_line(ui, cx, row.at);
        error_line(ui, cx, &name_error(row.at));
        let rect = line.response.rect;
        let focused = as_row.takes_keys(ui, &itself, rect);
        if focused || cx.row_answers(ui, row.list, row.index, Some(id)) {
            let edit = row_keys(ui, row.list, row.index, row.count);
            done.edit = done.edit.or(edit).filter(|edit| match edit {
                ListEdit::Remove(_) => true,
                ListEdit::Move(..) => as_row.ordered,
                ListEdit::Copy(_) | ListEdit::Below(_) => false,
            });
        }
        cx.drawn(ui, row.at, rect);
        cx.say_takers(ui, row.at);
        done.rect = Some(rect);
        done
    }

    fn name(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        row: &Row,
        held: &Map<String, Value>,
    ) -> Option<String> {
        let at = format!("{}/{NAME}", row.at);
        let id = ui.id().with(row.at).with("key");
        let drawn = ui.scope(|ui| {
            drafted(ui, id, row.name, |ui, draft| {
                InputField::new(draft).width(self.columns.name).show(ui)
            })
        });
        if self.of == Of::Command {
            let named = (NAME, schema::property(self.one, NAME));
            cells::tell(ui, cx, named, true, held, (&at, drawn.response.rect));
        }
        drawn
            .inner
            .filter(|typed| !typed.is_empty() && typed != row.name)
    }

    fn optional(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        row: &Row,
        held: &mut Map<String, Value>,
    ) -> FormChange {
        let at = format!("{}/{OPTIONAL}", row.at);
        let (response, pressed) = field::yes_or_no(ui, &cx.name_at(&at), Some(is_optional(held)));
        let optional = (OPTIONAL, schema::property(self.one, OPTIONAL));
        cells::tell(ui, cx, optional, false, held, (&at, response.rect));
        match pressed {
            Some(true) => {
                held.insert(OPTIONAL.to_owned(), Value::Bool(true));
            }
            Some(false) => {
                held.remove(OPTIONAL);
                held.remove(DEFAULT);
            }
            None => return FormChange::default(),
        }
        FormChange::at(&at)
    }

    /// What the parameter is where nothing is said for it: worked out as a routine is run, and a
    /// value of what is typed for a command's.
    fn default(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        row: &Row,
        held: &mut Map<String, Value>,
    ) -> FormChange {
        let at = format!("{}/{DEFAULT}", row.at);
        let shape = schema::property(self.one, DEFAULT);
        let blank = schema::blank_words(cx.root, shape).unwrap_or_default();
        let takes = cx.project.reader().from_json::<Takes>(&stated(held)).ok();
        let takes = takes.unwrap_or(Takes::FLOAT);
        let mut value = held.get(DEFAULT).cloned().unwrap_or(Value::Null);
        cx.empty = Some(blank.to_owned());
        let drawn = ui.scope(|ui| match (takes.table(), self.of) {
            (Some(table), _) => {
                let mut key = value.as_str().unwrap_or_default().to_owned();
                let none = vec![(String::new(), blank.to_owned())];
                if !picker::row_or_word(ui, cx, (table, none), &mut key, &at) {
                    return FormChange::default();
                }
                value = Some(key).filter(|key| !key.is_empty()).into();
                FormChange::at(&at)
            }
            (None, Of::Routine) => super::value(ui, cx, shape, &mut value, &at),
            (None, Of::Command) => typed(ui, cx, (takes, shape, blank), &mut value, &at),
        });
        cx.empty = None;
        let changed = drawn.inner;
        if changed.is_some() {
            super::put(held, DEFAULT, value);
        }
        let told = (DEFAULT, shape);
        cells::tell(ui, cx, told, false, held, (&at, drawn.response.rect));
        changed
    }

    /// The line under the table that adds one, by the name typed in it.
    fn adder(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        path: &str,
        taken: &[String],
    ) -> (Rect, Option<String>) {
        let id = ui.id().with(path).with("new-key");
        let mut typed = draft::draft_of(ui, id).unwrap_or_default();
        let grips = self.grips(taken.len());
        let row = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            if grips {
                ui.allocate_space(egui::vec2(self.columns.grip, 0.0));
            }
            let field = InputField::new(&mut typed)
                .hint("New parameter")
                .width(self.columns.name)
                .show(ui);
            if field.changed() {
                draft::set_draft(ui, id, &typed);
            }
            let confirmed = field.lost_focus() && ui.input(|i| EditorKey::Confirm.pressed(i));
            let adder = list_row::adder(ui, true, "Add");
            let added = (adder.clicked() || confirmed).then(|| {
                draft::clear_draft(ui, id);
                let names = taken.iter().cloned().collect();
                rows::free_name(
                    if typed.is_empty() {
                        "parameter"
                    } else {
                        &typed
                    },
                    &names,
                )
            });
            (adder.rect, added)
        });
        cx.drawn(
            ui,
            &format!("{path}{}", super::NEW_ENTRY),
            row.response.rect,
        );
        row.inner
    }
}

/// The word a parameter states it takes.
fn stated(held: &Map<String, Value>) -> Value {
    let stated = held.get(TAKES).cloned();
    stated
        .or_else(|| serial::json_of(&Takes::FLOAT).ok())
        .unwrap_or_default()
}

fn is_optional(held: &Map<String, Value>) -> bool {
    held.get(OPTIONAL)
        .and_then(Value::as_bool)
        .unwrap_or_default()
}

/// The box of the value a parameter of a command is that `takes` no thing of a kind, `blank` while
/// it holds none.
fn typed(
    ui: &mut Ui,
    cx: &mut FormCx,
    (takes, shape, blank): (Takes, &Value, &str),
    value: &mut Value,
    path: &str,
) -> FormChange {
    static INTEGER: LazyLock<Value> = LazyLock::new(|| schema_for!(i64).to_value());
    static FLOAT: LazyLock<Value> = LazyLock::new(|| schema_for!(f64).to_value());
    static TEXT: LazyLock<Value> = LazyLock::new(|| schema_for!(String).to_value());
    let picked = |ui: &mut Ui, cx: &mut FormCx, value: &mut Value, choices: &[(&str, Value)]| {
        let titles = [(blank, Value::Null)];
        let choices: Vec<&(&str, Value)> = titles.iter().chain(choices).collect();
        let named: Vec<Choice> = (choices.iter())
            .map(|(title, _)| Choice { title, about: None })
            .collect();
        let stands = choices.iter().position(|(_, held)| held == value);
        let width = ui.available_width();
        match values::one_of(ui, cx, &named, stands, path, width) {
            Some(index) => {
                *value = choices[index].1.clone();
                FormChange::at(path)
            }
            None => FormChange::default(),
        }
    };
    let plain = match takes.ty() {
        VariableType::Integer => &INTEGER,
        VariableType::Float => &FLOAT,
        VariableType::Text | VariableType::Name => &TEXT,
        VariableType::Boolean => {
            let answers = [("Yes", Value::Bool(true)), ("No", Value::Bool(false))];
            return picked(ui, cx, value, &answers);
        }
        VariableType::LocalPlayer | VariableType::GlobalPlayer => {
            let sender = CommandInputDef::sender();
            let Ok(sender) = cx.project.reader().to_json(&sender) else {
                return FormChange::default();
            };
            return picked(ui, cx, value, &[("Whoever sends it", sender)]);
        }
        _ => return super::value(ui, cx, shape, value, path),
    };
    let changed = values::plain(ui, cx, plain, value, path);
    if value.as_str() == Some("") {
        *value = Value::Null;
    }
    changed
}

fn column(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    // Bounded to one line, since what is centred within would else take the whole page's height.
    let line = egui::vec2(width, controls::CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(line, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_width(width);
        ui.set_min_height(controls::CONTROL_HEIGHT);
        add(ui);
    });
}

fn titled(ui: &mut Ui, title: &str, width: f32) {
    let line = egui::vec2(width, ui.spacing().interact_size.y);
    let from_left = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(line, from_left, |ui| {
        ui.set_min_width(width);
        ui.label(face::small_faint(title));
    });
}

fn told_of(ui: &Ui, row: &Row, done: &RowDone) -> ShownListRow {
    ShownListRow {
        pointer: row.at.to_owned(),
        said: row.name.to_owned(),
        rect: (done.rect.unwrap_or(Rect::NOTHING)).intersect(ui.clip_rect()),
        open: None,
        marked: list_row::marked(ui, row.list) == Some(row.index),
        marks: done.marks,
    }
}

fn tell(ui: &Ui, cx: &FormCx, path: &str, rows: Vec<ShownListRow>, adder: Rect) {
    if cx.is_told(ui) {
        let list = ShownList {
            pointer: path.to_owned(),
            heading: "Parameters".to_owned(),
            rows,
            add: Some(adder).filter(|rect| ui.clip_rect().intersects(*rect)),
        };
        shown::list(ui.ctx(), list);
    }
}
