//! The memories of a list as a table: whole on the page of the list, and on the page of every thing
//! that uses one of them in what it does.

use std::collections::HashMap;

use engine::core::content::{ContentFile, row_pointer, table_of};
use engine::systems::memory::{Forgets, MemoryDef, MemoryListDef, Remembered};
use engine::systems::registry;
use strum::VariantArray;
use ui::draft;
use ui::egui::{self, Align, Id, Label, Layout, Response, Sense, Ui, Vec2};
use ui::face;
use ui::field;
use ui::glyph::Mark;
use ui::input::{self, InputField};
use ui::link;
use ui::list_row;
use ui::menu;
use ui::{chip, controls, drag, ink, sheet, theme, words};

use crate::app::Editor;
use crate::deletion;
use crate::does;
use crate::forms::PageHeading;
use crate::memories::{self, HomeOffer, MemoryList, NEW_LIST, UsedMemories};
use crate::mentions;
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::picker::Dragged;
use crate::project::{ContentEdit, Project};
use crate::row_form::usages;
use crate::rules::{self, ListHome};
use crate::schema;

/// The memory being added, and the lists made from the pages that use none of them yet.
#[derive(Default)]
pub struct MemoriesView {
    adding: Option<AddedMemory>,
    /// The lists that got a memory from a thing's page, by the thing: they stay on it until its
    /// steps do.
    begun: HashMap<String, Vec<String>>,
}

/// A memory whose name is being typed.
struct AddedMemory {
    /// The list or the thing whose page the button pressed for it ends.
    under: String,
    name: String,
    /// The list it goes into, where that is asked.
    home: Option<HomeOffer>,
    /// The name being typed of a list to be made for it.
    list_name: Option<String>,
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
    table(editor, ui, &list, None);
    adder(editor, ui, path);
}

/// The part of the page of the thing at `page` that has the memories what it does uses, each list
/// of them whole.
pub(crate) fn on_page(editor: &mut Editor, ui: &mut Ui, page: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let used = UsedMemories::of(project, page);
    let begun = editor.views.memories.begun.get(page);
    let shows = |list: &MemoryList| {
        used.is_done_with(list) || begun.is_some_and(|begun| begun.contains(&list.path))
    };
    let mut lists = used.lists_first(project);
    lists.retain(shows);
    if lists.is_empty() && !has_steps(editor, page) {
        return;
    }
    let top = ui.cursor().min;
    sheet::section(ui, HEADING);
    editor.form.headings.push(PageHeading {
        title: HEADING.to_owned(),
        rect: egui::Rect::from_min_size(top, Vec2::splat(1.0)),
    });
    for list in &lists {
        caption(editor, ui, list);
        table(editor, ui, list, Some(&used));
        adder(editor, ui, &list.path);
        ui.add_space(6.0);
    }
    if lists.is_empty() {
        adder(editor, ui, page);
    }
}

const HEADING: &str = "Memories";

/// Whether the thing at `page` is of a kind that does things by steps.
fn has_steps(editor: &Editor, page: &str) -> bool {
    let Some(table) = table_of(page).filter(|_| registry().default_of(page).is_none()) else {
        return false;
    };
    let shape = editor.shapes.shape_of(table);
    let fields = schema::properties(shape);
    fields
        .into_iter()
        .any(|(_, field)| does::is_script(shape, field))
}

fn caption(editor: &mut Editor, ui: &mut Ui, list: &MemoryList) {
    ui.horizontal(|ui| {
        let opens = controls::leads_to(ui, &list.name);
        if let Some(press) = link::pressed(&opens) {
            let path = list.path.clone();
            editor.follow(press, |editor| {
                editor.open_row(MemoryListDef::TABLE, &path);
            });
        }
        let count = words::thousands(list.memories.len());
        ui.label(face::small_faint(format!("a list of {count}")));
    });
}

/// What was picked in the menu of a memory.
#[derive(Clone, Copy)]
enum MemoryAct {
    MoveToList,
    Duplicate,
    Delete,
}

/// The memories of `list` side by side, with what the page shown does with each where it is a
/// thing's: those it uses not are dimmed, and are changed on the page of the list.
fn table(editor: &mut Editor, ui: &mut Ui, list: &MemoryList, used: Option<&UsedMemories>) {
    if list.memories.is_empty() {
        return;
    }
    let id = ui.id().with(("memories", &list.path));
    let columns = Columns::within(ui, used.is_some());
    let mut acted = None;
    let places: HashMap<&str, usize> = places_of(editor, list);
    egui::Grid::new(id)
        .spacing(Vec2::new(GAP, 5.0))
        .min_col_width(0.0)
        .show(ui, |ui| {
            ui.label("");
            ui.label(face::small_faint("Name"));
            columns.kinds_beside(ui, |ui| columns.head_kinds(ui));
            if used.is_some() {
                ui.label(face::small_faint(ON_THIS_PAGE));
            }
            ui.label(face::small_faint(USED_BY));
            ui.end_row();
            columns.kinds_under(ui, |ui| columns.head_kinds(ui));
            for memory in &list.memories {
                let does = used.map(|used| used.of_word(&memory.word));
                let dimmed = does.is_some_and(|does| !does.is_done());
                let top = ui.cursor().min;
                grip(ui, memory);
                name(editor, ui, memory, columns.name, dimmed);
                columns.kinds_beside(ui, |ui| kinds(editor, ui, list, memory, &columns, dimmed));
                if let Some(does) = does {
                    ui.label(shade(face::body(does.said()), dimmed));
                }
                used_by(editor, ui, memory, dimmed);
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
                columns.kinds_under(ui, |ui| kinds(editor, ui, list, memory, &columns, dimmed));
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
const ON_THIS_PAGE: &str = "On this page";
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
    fn within(ui: &Ui, on_thing: bool) -> Columns {
        let holds = widest(ui, Remembered::VARIANTS, memories::holds);
        let forgets = widest(ui, Forgets::VARIANTS, memories::forgets);
        let kinds = holds + GAP + forgets;
        let head = |said: &str| {
            let said = egui::WidgetText::from(face::small_faint(said));
            let wrap = Some(egui::TextWrapMode::Extend);
            let said = said.into_galley(ui, wrap, f32::INFINITY, egui::TextStyle::Body);
            said.size().x + GAP
        };
        let here = if on_thing { head(ON_THIS_PAGE) } else { 0.0 };
        let rest = GRIP + GAP + here + head(USED_BY) + controls::CONTROL_HEIGHT;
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

fn shade(text: egui::RichText, dimmed: bool) -> egui::RichText {
    if dimmed { text.color(ink::INK3) } else { text }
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

fn name(editor: &mut Editor, ui: &mut Ui, memory: &MemoryDef, width: f32, dimmed: bool) {
    if dimmed {
        let said = Label::new(shade(face::body(memory.name.as_str()), true)).truncate();
        cell(ui, control(width), |ui| ui.add(said));
        return;
    }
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
    dimmed: bool,
) {
    let called = &memory.name;
    if dimmed {
        for (width, said) in [
            (columns.holds, memories::holds(memory.holds)),
            (columns.forgets, memories::forgets(memory.forgets)),
        ] {
            cell(ui, control(width), |ui| {
                ui.label(shade(face::body(said), true))
            });
        }
        return;
    }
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

fn used_by(editor: &mut Editor, ui: &mut Ui, memory: &MemoryDef, dimmed: bool) {
    let path = rules::path_of(MemoryDef::TABLE, &memory.word);
    let count = words::thousands(usages::count(editor, &path));
    let shade = if dimmed { ink::INK3 } else { theme::MUTED };
    let used = chip::picker(ui, count.as_str(), theme::INPUT, shade);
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

/// The button that ends the list at `under`, or the page of the thing there that uses no memory: it
/// asks the name of one more, and on a thing's page the list it goes into.
fn adder(editor: &mut Editor, ui: &mut Ui, under: &str) {
    let adding = editor
        .views
        .memories
        .adding
        .take_if(|adding| adding.under == under);
    let Some(adding) = adding else {
        ui.add_space(4.0);
        if list_row::adder(ui, true, &words::capitalised(MemoryDef::ONE)).clicked() {
            begin(editor, under);
        }
        return;
    };
    editor.views.memories.adding = name_new(editor, ui, adding);
}

fn begin(editor: &mut Editor, under: &str) {
    let of_list = table_of(under) == Some(MemoryListDef::TABLE);
    let home = match &editor.project {
        Some(project) if !of_list => memories::homes(project, Some(under)).into_iter().next(),
        _ => None,
    };
    editor.views.memories.adding = Some(AddedMemory {
        under: under.to_owned(),
        name: String::new(),
        home,
        list_name: None,
        refused: None,
        reached: false,
    });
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
    let asks_list = adding.home.is_some();
    let mut makes = false;
    let mut leaves = false;
    ui.horizontal(|ui| {
        let id = ui.id().with(("new memory", &adding.under));
        let before = adding.name.clone();
        let called = (id, "The memory's name");
        let name = name_box(ui, project, called, &mut adding.name, NAME);
        if !std::mem::replace(&mut adding.reached, true) {
            name.request_focus();
        }
        if adding.name != before {
            adding.refused = None;
        }
        leaves = ui.input(|input| ui::keys::pressed(input, ui::keys::CANCEL));
        makes = if asks_list {
            input::committed(ui, &name)
        } else {
            name.lost_focus() && !leaves
        };
        if asks_list {
            home_of_new(project, ui, &mut adding);
            let named = !adding.name.trim().is_empty();
            makes |= controls::button_if(ui, named, "Make").clicked();
        }
    });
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
    let home = match (&adding.home, &adding.list_name) {
        (_, Some(typed)) if !typed.trim().is_empty() => ListHome::New(typed.trim().to_owned()),
        (Some(offer), _) => offer.home.clone(),
        (None, _) => ListHome::Known(adding.under.clone()),
    };
    match rules::add_to(editor, MemoryDef::TABLE, &named, Some(&home)) {
        Ok(made) => {
            let list = editor.project.as_ref();
            let list = list.and_then(|project| rules::list_of(project, &made));
            if let Some(list) = list.filter(|_| asks_list) {
                let begun = &mut editor.views.memories.begun;
                begun.entry(adding.under).or_default().push(list);
            }
            None
        }
        Err(refused) => {
            adding.refused = Some(refused);
            adding.reached = false;
            Some(adding)
        }
    }
}

/// The dropdown of the lists the memory `adding` may go into, and the box of the name of a new one
/// where that is picked.
fn home_of_new(project: &Project, ui: &mut Ui, adding: &mut AddedMemory) {
    ui.label(face::body("in"));
    let offers = memories::homes(project, Some(&adding.under));
    let title = adding.home.as_ref().map(|home| home.title.clone());
    let shown = match &adding.list_name {
        Some(_) => NEW_LIST.to_owned(),
        None => title.unwrap_or_default(),
    };
    controls::combo(ui.id().with("home of the new memory"))
        .named("The list it goes into")
        .selected_text(shown)
        .width(HOME)
        .truncate()
        .show_ui(ui, |ui| {
            for offer in offers {
                let on = adding.list_name.is_none() && adding.home.as_ref() == Some(&offer);
                if ui
                    .add(controls::lit_line(on, offer.title.as_str()))
                    .clicked()
                {
                    adding.home = Some(offer);
                    adding.list_name = None;
                }
            }
            let naming = controls::lit_line(adding.list_name.is_some(), NEW_LIST);
            if ui.add(naming).clicked() {
                adding.list_name = Some(String::new());
            }
        });
    if let Some(typed) = &mut adding.list_name {
        let called = (ui.id().with("new list"), "The list's name");
        name_box(ui, project, called, typed, HOME);
    }
}

const HOME: f32 = 170.0;
