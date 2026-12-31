//! The memories of a list as a table, on the page of the list.

use std::collections::HashMap;

use engine::core::content::{ContentFile, row_pointer};
use engine::systems::memory::{Forgets, MemoryDef, MemoryListDef, Remembered};
use strum::VariantArray;
use ui::draft;
use ui::egui::{self, Align, Id, Layout, Response, Sense, Ui, Vec2};
use ui::face;
use ui::field;
use ui::glyph::Mark;
use ui::input::{self, InputField};
use ui::list_row;
use ui::menu;
use ui::{chip, controls, drag, ink, space, theme, words};

use crate::app::Editor;
use crate::deletion;
use crate::memories::{self, MemoryList, UsedMemories};
use crate::mentions;
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::picker::Dragged;
use crate::project::{ContentEdit, Project};
use crate::row_form::usages;
use crate::rules::{self, ListHome};

/// The memory being added.
#[derive(Default)]
pub struct MemoriesView {
    adding: Option<AddedMemory>,
}

/// A memory whose name is being typed.
struct AddedMemory {
    /// The list it goes into.
    list: String,
    name: String,
    refused: Option<String>,
    reached: bool,
}

/// The page of the list at `path`, under its head.
pub(crate) fn of_list(editor: &mut Editor, ui: &mut Ui, path: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let lists = UsedMemories::default().lists_first(project).into_iter();
    let Some(list) = lists.into_iter().find(|list| list.path == path) else {
        return;
    };
    table(editor, ui, &list);
    adder(editor, ui, path);
}

/// What was picked in the menu of a memory.
#[derive(Clone, Copy)]
enum MemoryAct {
    MoveToList,
    Duplicate,
    Delete,
}

/// The memories of `list`, one under the other.
fn table(editor: &mut Editor, ui: &mut Ui, list: &MemoryList) {
    if list.memories.is_empty() {
        return;
    }
    let id = ui.id().with(("memories", &list.path));
    let columns = Columns::within(ui);
    let mut acted = None;
    let places: HashMap<&str, usize> = places_of(editor, list);
    egui::Grid::new(id)
        .spacing(Vec2::new(GAP, 5.0))
        .min_col_width(0.0)
        .show(ui, |ui| {
            ui.label("");
            ui.label(face::small_faint("Name"));
            columns.kinds_beside(ui, |ui| columns.head_kinds(ui));
            ui.label(face::small_faint(USED_BY));
            ui.end_row();
            columns.kinds_under(ui, |ui| columns.head_kinds(ui));
            for memory in &list.memories {
                let top = ui.cursor().min;
                grip(ui, memory);
                name(editor, ui, memory, columns.name);
                columns.kinds_beside(ui, |ui| kinds(editor, ui, list, memory, &columns));
                used_by(editor, ui, memory);
                if let Some(act) = menu_of(ui, memory) {
                    acted = Some((memory.word.clone(), act));
                }
                let row = egui::Rect::from_min_max(top, ui.cursor().min).union(
                    egui::Rect::from_min_size(top, Vec2::new(ui.min_rect().width(), ROW)),
                );
                if let Some(at) = places.get(memory.word.as_str()) {
                    let pointer = row_pointer(MemoryDef::TABLE, *at);
                    editor.form.landing.drawn(ui, &list.path, &pointer, row);
                }
                ui.end_row();
                columns.kinds_under(ui, |ui| kinds(editor, ui, list, memory, &columns));
            }
        });
    if let Some((word, act)) = acted {
        self::act(editor, &rules::path_of(MemoryDef::TABLE, &word), act);
    }
}

const ROW: f32 = 28.0;
const NAME: f32 = 220.0;
const LEAST_NAME: f32 = 150.0;
const WIDEST_NAME: f32 = 340.0;
const HEAD: f32 = 18.0;
const GRIP: f32 = 16.0;
const GAP: f32 = 10.0;
const USED_BY: &str = "Used by";

/// How wide what the table shows of a memory stands, so that all of it is in sight.
struct Columns {
    name: f32,
    holds: f32,
    forgets: f32,
    /// Whether what a memory holds and when it is forgotten stand under its name, for want of room
    /// beside it.
    under: bool,
}

impl Columns {
    fn within(ui: &Ui) -> Columns {
        let holds = widest(ui, Remembered::VARIANTS, memories::holds);
        let forgets = widest(ui, Forgets::VARIANTS, memories::forgets);
        let kinds = holds + GAP + forgets;
        let head = |said: &str| {
            let said = egui::WidgetText::from(face::small_faint(said));
            let wrap = Some(egui::TextWrapMode::Extend);
            let said = said.into_galley(ui, wrap, f32::INFINITY, egui::TextStyle::Body);
            said.size().x + GAP
        };
        let rest = GRIP + GAP + head(USED_BY) + controls::CONTROL_HEIGHT;
        let beside = ui.available_width() - rest - kinds - 2.0 * GAP;
        let under = beside < LEAST_NAME;
        Columns {
            name: if under {
                kinds
            } else {
                beside.min(WIDEST_NAME)
            },
            holds,
            forgets,
            under,
        }
    }

    fn kinds_beside(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        if !self.under {
            add(ui);
        }
    }

    fn kinds_under(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        if self.under {
            ui.label("");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                add(ui);
            });
            ui.end_row();
        }
    }

    fn head_kinds(&self, ui: &mut Ui) {
        for (width, title) in [(self.holds, "Holds"), (self.forgets, "Forgets")] {
            cell(ui, Vec2::new(width, HEAD), |ui| {
                ui.label(face::small_faint(title))
            });
        }
    }
}

fn widest<T: Copy>(ui: &Ui, kinds: &[T], title: fn(T) -> String) -> f32 {
    let titles: Vec<String> = kinds.iter().map(|kind| title(*kind)).collect();
    field::kinds_width(ui, titles.iter().map(String::as_str))
}

/// What `add` draws in the middle of `size`, whatever room its column took so far.
fn cell<R>(ui: &mut Ui, size: Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    let middle = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(size, middle, |ui| {
        ui.set_min_size(size);
        add(ui)
    })
    .inner
}

fn control(width: f32) -> Vec2 {
    Vec2::new(width, controls::CONTROL_HEIGHT)
}

/// The place each memory of `list` has in its file.
fn places_of<'l>(editor: &Editor, list: &'l MemoryList) -> HashMap<&'l str, usize> {
    let rows = editor
        .project
        .as_ref()
        .map(|project| rules::rows_of(project, &list.path))
        .unwrap_or_default();
    let at = |memory: &'l MemoryDef| {
        let path = rules::path_of(MemoryDef::TABLE, &memory.word);
        let at = rows.iter().position(|row| *row == path)?;
        Some((memory.word.as_str(), at))
    };
    list.memories.iter().filter_map(at).collect()
}

/// What the memory is carried by onto a list, or onto a box that takes one.
fn grip(ui: &mut Ui, memory: &MemoryDef) {
    let (rect, response) = ui.allocate_exact_size(control(GRIP), Sense::drag());
    let carried = Dragged::Row {
        table: MemoryDef::TABLE.to_owned(),
        key: memory.word.clone(),
    };
    response.widget_info(|| {
        let said = format!("Carry {}", memory.name);
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), said)
    });
    let held = drag::carried::<Dragged>(ui.ctx()).as_ref() == Some(&carried);
    if response.drag_started() {
        drag::carry(ui.ctx(), carried);
    }
    let color = if held || response.hovered() {
        ink::INK2
    } else {
        ink::INK3
    };
    Mark::Grip.paint(ui.painter(), rect, color);
    response.on_hover_cursor(egui::CursorIcon::Grab);
}

fn name(editor: &mut Editor, ui: &mut Ui, memory: &MemoryDef, width: f32) {
    let Some(project) = &editor.project else {
        return;
    };
    let id = Id::new(("memory name", &memory.word));
    let box_id = id.with("box");
    let typing = ui.memory(|memory| memory.has_focus(box_id)) || draft::draft_of(ui, id).is_some();
    let held = if typing {
        mentions::shown(project, memory.name.written())
    } else {
        memory.name.to_string()
    };
    let typed = draft::drafted(ui, id, &held, |ui, text| {
        let said = format!("The name of {}", memory.name);
        name_box(ui, project, (box_id, &said), text, width)
    });
    if !typing {
        // The box was drawn with the name as it reads, which holds none of what the name refers to,
        // so a place in it is none in the name as it is written.
        draft::clear_draft(ui, id);
        let written = mentions::shown(project, memory.name.written());
        if ui.memory(|memory| memory.has_focus(box_id)) && written != held {
            input::caret_to_end(ui.ctx(), box_id, &written);
        }
        return;
    }
    let Some(typed) = typed else {
        return;
    };
    let path = rules::path_of(MemoryDef::TABLE, &memory.word);
    let renamed = match typed.trim() {
        "" => Err("A memory needs a name".to_owned()),
        name => rules::rename(editor, &path, name),
    };
    if let Err(refused) = renamed {
        editor.warn(refused);
    }
}

fn kinds(
    editor: &mut Editor,
    ui: &mut Ui,
    list: &MemoryList,
    memory: &MemoryDef,
    columns: &Columns,
) {
    let called = &memory.name;
    let mut changed = memory.clone();
    let what = format!("What {called} holds");
    let when = format!("When {called} is forgotten");
    let holds = cell(ui, control(columns.holds), |ui| {
        let kinds = Remembered::VARIANTS;
        field::kind_of(ui, &what, kinds, memories::holds, &mut changed.holds).1
    });
    let forgets = cell(ui, control(columns.forgets), |ui| {
        let kinds = Forgets::VARIANTS;
        field::kind_of(ui, &when, kinds, memories::forgets, &mut changed.forgets).1
    });
    let label = match (holds, forgets) {
        (true, _) => format!("Edit what {called} holds"),
        (_, true) => format!("Edit when {called} is forgotten"),
        _ => return,
    };
    editor.change::<MemoryListDef>(ContentEdit::new(label), &list.path, |list| {
        let mut rows = list.memories.iter_mut();
        if let Some(row) = rows.find(|row| row.word == changed.word) {
            *row = changed;
        }
        Ok(())
    });
}

fn used_by(editor: &mut Editor, ui: &mut Ui, memory: &MemoryDef) {
    let path = rules::path_of(MemoryDef::TABLE, &memory.word);
    let count = words::thousands(usages::count(editor, &path));
    let used = chip::picker(ui, count.as_str(), theme::INPUT, theme::MUTED);
    used.widget_info(|| {
        let said = format!("{} is used by {count}", memory.name);
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, said)
    });
    usages::used_by(editor, &used, &path);
}

fn menu_of(ui: &mut Ui, memory: &MemoryDef) -> Option<MemoryAct> {
    let said = format!("What can be done to {}", memory.name);
    let more = controls::tool(ui, Mark::More, &said, true);
    let picked = egui::Popup::menu(&more).show(|ui| {
        [
            ("Move to a list…", MemoryAct::MoveToList),
            ("Duplicate", MemoryAct::Duplicate),
            ("Delete", MemoryAct::Delete),
        ]
        .into_iter()
        .filter(|(label, _)| menu::entry(ui, *label).clicked())
        .map(|(_, act)| act)
        .last()
    });
    picked?.inner
}

fn act(editor: &mut Editor, path: &str, act: MemoryAct) {
    match act {
        MemoryAct::MoveToList => ask_list(editor, path),
        MemoryAct::Duplicate => {
            if let Err(refused) = rules::duplicate(editor, &[path.to_owned()]) {
                editor.warn(refused);
            }
        }
        MemoryAct::Delete => deletion::delete(editor, vec![path.to_owned()]),
    }
}

/// Asks which list the memory at `path` goes to, one there is or a new one.
fn ask_list(editor: &mut Editor, path: &str) {
    let name = editor.name_of(path);
    let Some(project) = &editor.project else {
        return;
    };
    let own = rules::list_of(project, path);
    let mut options = project.names_of(MemoryListDef::TABLE);
    options.retain(|list| Some(list) != own.as_ref());
    editor.dialogs.push(ModalDialog::PickRow(PickRowDialog {
        title: format!("Move {name} to a list"),
        table: MemoryListDef::TABLE.to_owned(),
        search: String::new(),
        picked: None,
        options,
        then: PickRowThen::MoveToList(vec![path.to_owned()]),
    }));
}

/// The button that ends the list at `list`: it asks the name of one more.
fn adder(editor: &mut Editor, ui: &mut Ui, list: &str) {
    let adding = editor
        .views
        .memories
        .adding
        .take_if(|adding| adding.list == list);
    let Some(adding) = adding else {
        space::group(ui);
        if list_row::adder(ui, true, &words::capitalised(MemoryDef::ONE)).clicked() {
            editor.views.memories.adding = Some(AddedMemory {
                list: list.to_owned(),
                name: String::new(),
                refused: None,
                reached: false,
            });
        }
        return;
    };
    editor.views.memories.adding = name_new(editor, ui, adding);
}

/// The box `id`, called `called`, that a memory or a list is named in: the name may hold the names of
/// the game's things.
fn name_box(
    ui: &mut Ui,
    project: &Project,
    (id, called): (Id, &str),
    typed: &mut String,
    width: f32,
) -> Response {
    let field = mentions::offering(ui, project, id, typed, |ui, typed, holds| {
        let field = InputField::new(typed).id(id).hint("Its name").width(width);
        let field = if holds { field.holds_focus() } else { field };
        field.show(ui)
    });
    field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, called));
    field
}

/// The box `adding` is named in. Gives it back while it is still being named.
fn name_new(editor: &mut Editor, ui: &mut Ui, mut adding: AddedMemory) -> Option<AddedMemory> {
    let project = editor.project.as_ref()?;
    let id = ui.id().with(("new memory", &adding.list));
    let before = adding.name.clone();
    let called = (id, "The memory's name");
    let name = name_box(ui, project, called, &mut adding.name, NAME);
    if !std::mem::replace(&mut adding.reached, true) {
        name.request_focus();
    }
    if adding.name != before {
        adding.refused = None;
    }
    let leaves = ui.input(|input| ui::keys::pressed(input, ui::keys::CANCEL));
    let makes = name.lost_focus() && !leaves;
    if let Some(refused) = &adding.refused {
        field::refusal(ui, refused);
    }
    let named = adding.name.trim().to_owned();
    if leaves || makes && named.is_empty() {
        return None;
    }
    if !makes {
        return Some(adding);
    }
    let home = ListHome::Known(adding.list.clone());
    match rules::add_to(editor, MemoryDef::TABLE, &named, Some(&home)) {
        Ok(_) => None,
        Err(refused) => {
            adding.refused = Some(refused);
            adding.reached = false;
            Some(adding)
        }
    }
}
