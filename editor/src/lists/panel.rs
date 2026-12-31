//! The list panel: the open list under its title, its filter and its buttons, or the things in
//! the area in front.

use std::collections::BTreeSet;

use engine::core::content::name_of;
use engine::core::gui;
use engine::systems::probe::{EditorListChip, EditorListShown, EditorRegion};
use strum::VariantArray;
use ui::egui::{self, Id, Ui};
use ui::face::TextRole;
use ui::glyph::Mark;
use ui::main_menu::{MenuEntry, MenuSection};
use ui::{chip, controls, ends, ink, input, link, space};

use super::source::{ListAction, ListRows, new_label, pictured, said_in_place};
use super::{
    BesidePage, EditorList, EditorSection, ListedThings, current_folder, list_of_kind, new_file,
    open_entry, open_list, page_of, show_list,
};
use crate::app::Editor;
use crate::deletion;
use crate::import;
use crate::import::sheet::SheetPlace;
use crate::keymap::EditorKey;
use crate::moves::fixed_place;
use crate::naming;
use crate::picker::Dragged;
use crate::row_form;
use crate::rows;
use crate::rules::{self, ListHome};
use crate::shell;
use crate::shown::{self, ShownMenuEntry, ShownSection};
use crate::tabs::{EditorPage, page_in_front};
use crate::thing_menu::{self, ThingAction};
use crate::tree::{self, TreeLook};
use crate::views::area;
use crate::views::spreadsheet;

/// How wide the window is, in points, below which the panel opens over the page.
const NARROW: f32 = 1100.0;
/// How wide the panel is, in points, from which pictures stand side by side in it.
const GRID_FROM: f32 = 400.0;
const CARD: f32 = 104.0;
const NOT_USED: &str = "Not used";
const HAS_PROBLEMS: &str = "Has problems";

pub(crate) fn narrow(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() < NARROW
}

/// Whether the panel shows, beside the page or over it.
pub fn is_shown(editor: &Editor, ctx: &egui::Context) -> bool {
    let has_room = editor.whole_script().is_none();
    if matches!(editor.lists.beside, BesidePage::Nothing(_)) || !has_room {
        false
    } else if narrow(ctx) {
        editor.lists.over_page
    } else {
        !editor.lists.folded
    }
}

/// A press on `list` of the main menu: opens it, or folds the panel away when that is what shows.
pub fn press_list(editor: &mut Editor, ctx: &egui::Context, list: &'static EditorList) {
    let lit = is_shown(editor, ctx) && !editor.lists.shows_scene() && open_list(editor) == list;
    if lit && narrow(ctx) {
        editor.lists.over_page = false;
    } else if lit {
        editor.lists.folded = true;
    } else {
        show_list(editor, list);
    }
}

/// Takes the panel off the page it stands over.
pub(crate) fn close_over_page(editor: &mut Editor) {
    editor.lists.over_page = false;
}

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui) {
    if holds_still(editor) {
        ui.disable();
    }
    if editor.lists.shows_scene()
        && let Some(EditorPage::Area { key } | EditorPage::Group { key }) = page_in_front(editor)
    {
        scene(editor, ui, &key);
    } else {
        list(editor, ui);
    }
}

/// Whether the lists wait for what the page in front is in the middle of.
fn holds_still(editor: &Editor) -> bool {
    match page_in_front(editor) {
        Some(EditorPage::Area { key } | EditorPage::Group { key }) => {
            area::height_import::holds(editor, &area::view_key(&key))
        }
        _ => false,
    }
}

fn scene(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let name = editor.name_of(bundle);
    ui.horizontal(|ui| {
        let back = controls::tool(ui, Mark::Back, "Back to the lists", true);
        if back.clicked() {
            let list = open_entry(editor);
            show_list(editor, list);
        }
        ui.add(egui::Label::new(TextRole::Section.job(&name, ink::RUBRIC)).truncate());
    });
    space::group(ui);
    area::left(editor, ui, bundle);
}

fn list(editor: &mut Editor, ui: &mut Ui) {
    let list = open_list(editor);
    let entered = filter_row(editor, ui, list);
    space::group(ui);
    buttons_row(editor, ui, list);
    space::group(ui);
    let shown = rows_of(editor, ui, list, entered);
    act_on(editor, ui, list, shown);
}

fn filter_row(editor: &mut Editor, ui: &mut Ui, list: &'static EditorList) -> bool {
    let mut entered = false;
    ui.horizontal(|ui| {
        ends::show(
            ui,
            editor,
            |editor, ui| {
                let response = input::clearable_search(
                    ui,
                    &mut editor.lists.filter,
                    "Filter…",
                    "Clear the filter",
                );
                shown::list_head(ui.ctx(), |head| head.filter = response.rect);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::TextEdit,
                        true,
                        format!("Filter {}", list.title),
                    )
                });
                if response.has_focus() && ui.input(|i| EditorKey::Cancel.pressed(i)) {
                    editor.lists.filter.clear();
                }
                entered = response.lost_focus() && ui.input(|i| EditorKey::Confirm.pressed(i));
            },
            |editor, ui| {
                let ListedThings::Kind(table) = list.holds else {
                    return;
                };
                let button = controls::marked(ui, Mark::Table, "Table")
                    .on_hover_text(format!("{} side by side", list.title));
                shown::list_head(ui.ctx(), |head| head.table = Some(button.rect));
                if let Some(press) = link::pressed(&button) {
                    let table = table.to_owned();
                    editor.follow(press, |editor| {
                        editor.open_page(EditorPage::Spreadsheet { table });
                    });
                }
            },
        );
    });
    entered
}

fn buttons_row(editor: &mut Editor, ui: &mut Ui, list: &'static EditorList) {
    ui.horizontal_wrapped(|ui| {
        if list.makes_new() {
            let cap = EditorKey::New.cap();
            let answers = by_key(editor) == NewByKey::Listed;
            let new = controls::keyed(ui, &new_label(list), answers.then_some(&cap), true);
            shown::list_head(ui.ctx(), |head| head.new = Some(new.rect));
            if new.clicked() {
                new_in_open_list(editor);
            }
        }
        if matches!(list.holds, ListedThings::Kind(_)) {
            let only = &mut editor.lists.only_with_problems;
            narrows(
                ui,
                only,
                HAS_PROBLEMS,
                Some("The game can't be started before fixing these issues"),
            );
        }
        if matches!(list.holds, ListedThings::Kind(_) | ListedThings::Media(_)) {
            let only = &mut editor.lists.only_unused;
            narrows(ui, only, NOT_USED, None);
        }
    });
}

/// What has the list show `only` a part of it, called `name`, or all of it again.
fn narrows(ui: &mut Ui, only: &mut bool, name: &'static str, about: Option<&str>) {
    let on = *only;
    let cross = if on { " ×" } else { "" };
    let mut pressed = chip::toggle(ui, &format!("{name}{cross}"), on);
    if let Some(about) = about {
        pressed = pressed.on_hover_text(about);
    }
    shown::list_head(ui.ctx(), |head| head.chips.push((name, on, pressed.rect)));
    if pressed.clicked() {
        *only = !on;
    }
}

pub(crate) fn new_in_open_list(editor: &mut Editor) {
    let list = open_list(editor);
    if editor.project.is_some() && list.makes_new() {
        let folder = current_folder(editor);
        new_in(editor, list, &folder);
    }
}

/// What the key for a new thing makes.
#[derive(Clone, Debug, PartialEq)]
enum NewByKey {
    /// One more row of the table in front, of this kind.
    Row(String),
    /// One more thing of the open list.
    Listed,
}

fn by_key(editor: &Editor) -> NewByKey {
    let listed = |table: &str| list_of_kind(table) == Some(open_list(editor));
    match page_in_front(editor) {
        Some(EditorPage::Spreadsheet { table }) if !listed(&table) => NewByKey::Row(table),
        _ => NewByKey::Listed,
    }
}

/// Makes one more thing, as the key for it says: of the table in front, else of the open list.
pub(crate) fn new_by_key(editor: &mut Editor) {
    match by_key(editor) {
        NewByKey::Row(table) => spreadsheet::new_row(editor, &table),
        NewByKey::Listed => new_in_open_list(editor),
    }
}

fn new_in(editor: &mut Editor, list: &'static EditorList, folder: &str) {
    match list.holds {
        ListedThings::Kind(table) => new_file(editor, table),
        ListedThings::Media(_) => import_files(editor, folder),
        ListedThings::Notes => match rows::new_note(editor, folder) {
            Ok(path) => {
                editor.open_media(&path);
                super::begin_rename(editor, &path);
            }
            Err(error) => editor.warn(error),
        },
        ListedThings::Page(_) | ListedThings::Rules | ListedThings::Defaults => {}
    }
}

fn import_files(editor: &mut Editor, folder: &str) {
    if let Some(sources) = rows::picked_files(rfd::FileDialog::new().set_title("Import files")) {
        import::begin(editor, SheetPlace::Folder(folder.to_owned()), sources);
    }
}

/// The rows of `list` as what takes the keys.
pub(crate) fn tree_id(list: &EditorList) -> Id {
    Id::new(("list", list.title))
}

/// What the designer did to the rows this frame.
struct RowsShown {
    response: Option<tree::TreeResponse<ListAction>>,
    first: Option<String>,
    /// Everything listed, asked for only to mark it all.
    all: Option<Vec<String>>,
}

fn rows_of(
    editor: &mut Editor,
    ui: &mut Ui,
    list: &'static EditorList,
    entered: bool,
) -> RowsShown {
    let id = tree_id(list);
    let wide = ui.available_width();
    let mut search_all = false;
    let Editor {
        project,
        lists,
        form,
        ..
    } = &mut *editor;
    let mut shown = RowsShown {
        response: None,
        first: None,
        all: None,
    };
    let Some(project) = project.as_ref() else {
        return shown;
    };
    let filter = lists.filter.trim().to_owned();
    let (problems, unused) = (lists.only_with_problems, lists.only_unused);
    let folded = lists.state(list).folded.clone();
    let mut rows =
        ListRows::new(project, lists, list).with_pictures(ui.ctx(), &mut form.thumbnails);
    if wide >= GRID_FROM && pictured(list) {
        rows.look = TreeLook::List {
            columns: Some((wide / CARD).floor().max(1.0) as usize),
            told: false,
        };
    }
    if rows.holds_none() {
        said_in_place(ui, |ui| {
            ui.label(format!("No {} yet.", in_a_sentence(list.title)));
        });
        return shown;
    }
    if rows.finds_none() {
        said_in_place(ui, |ui| {
            if filter.is_empty() {
                ui.label(match (problems, unused) {
                    (true, true) => "Nothing here that is not used has problems.",
                    (true, false) => "Nothing here has problems.",
                    (false, _) => "Everything here is used.",
                });
            } else {
                ui.label(format!("Nothing here is called '{filter}'."));
                search_all = controls::button(ui, "Search everything for it →").clicked();
            }
        });
    } else {
        let groups = rows.groups();
        shown.first = entered.then(|| rows.first()).flatten();
        shown.all = ui
            .input(|i| EditorKey::SelectAll.pressed(i))
            .then(|| rows.things());
        let mut open: BTreeSet<String> = groups.difference(&folded).cloned().collect();
        let state = lists.state(list);
        let (response, changed) =
            tree::show(ui, list.name(), id, &mut state.tree, &rows, &mut open);
        if changed {
            state.folded = groups.difference(&open).cloned().collect();
        }
        shown.response = Some(response);
    }
    drop(rows);
    if search_all {
        editor.search.open_for(&filter);
    }
    shown
}

/// A list's title inside a sentence.
fn in_a_sentence(title: &str) -> String {
    title.to_lowercase()
}

fn act_on(editor: &mut Editor, ui: &mut Ui, list: &'static EditorList, shown: RowsShown) {
    if let Some(first) = shown.first {
        open(editor, ui, list, &first, false);
    }
    let hovered = ui.ui_contains_pointer();
    let mut focused = false;
    if let Some(response) = shown.response {
        focused = response.focused;
        for path in response.clicked.iter().chain(&response.activated) {
            open(editor, ui, list, path, false);
        }
        for path in &response.apart {
            open(editor, ui, list, path, true);
        }
        if let Some(marked) = &response.selected {
            mark_together(editor, list, marked);
        }
        if let Some((paths, drop)) = response.dropped
            && let Err(error) = rows::move_into(editor, &paths, &drop.folder)
        {
            editor.warn(error);
        }
        if let Some((Dragged::Row { table, key }, list)) = response.taken {
            let row = rules::path_of(&table, &key);
            if let Err(error) = rules::move_to(editor, &[row], &ListHome::Known(list)) {
                editor.warn(error);
            }
        }
        if let Some((path, name)) = response.renamed {
            renamed(editor, list, &path, &name);
        }
        forget_refused(editor);
        if let Some(action) = response.action {
            act(editor, list, action);
        }
    }
    if ui.ctx().text_edit_focused() || !(focused || hovered) {
        return;
    }
    if focused && let Some(all) = shown.all {
        editor.lists.state(list).tree.select(all.clone());
        mark_together(editor, list, &all);
    }
    keys(editor, ui, list);
}

/// Has the page in front be about everything `marked` in `list`: several things on one page, and
/// one again on its own.
fn mark_together(editor: &mut Editor, list: &'static EditorList, marked: &[String]) {
    let Some(project) = editor.project.as_ref().filter(|_| !list.is_fixed()) else {
        return;
    };
    let index = project.files.index();
    if marked.iter().any(|id| !index.holds_thing(id)) {
        return;
    }
    let several = matches!(page_in_front(editor), Some(EditorPage::Rows { .. }));
    let page = match marked {
        [] => return,
        [one] if several => page_of(project, list, one),
        [_] => return,
        several => Some(EditorPage::Rows {
            table: list.name().to_owned(),
            keys: several.to_vec(),
        }),
    };
    match page {
        Some(page) if several => editor.turn_page_into(page),
        Some(page) => editor.open_page(page),
        None => {}
    }
}

fn renamed(editor: &mut Editor, list: &'static EditorList, path: &str, name: &str) {
    match rows::rename(editor, path, name) {
        Ok(renamed) => {
            let state = editor.lists.state(list);
            if state.made_groups.remove(path) {
                state.made_groups.insert(renamed);
            }
        }
        Err(error) => {
            editor.warn(error.clone());
            editor.lists.state(list).tree.begin_rename(path, name);
            editor.lists.refused = Some(error);
        }
    }
}

/// Takes what was refused of a name off the line, once it is no longer being typed.
fn forget_refused(editor: &mut Editor) {
    if super::renaming(editor).is_none()
        && let Some(refused) = editor.lists.refused.take()
    {
        editor.messages.withdraw(&refused);
    }
}

/// Opens the page of the row `id`, in a tab of its own when `apart`; the panel standing over the
/// page has done its work then.
fn open(editor: &mut Editor, ui: &Ui, list: &'static EditorList, id: &str, apart: bool) {
    let page = editor
        .project
        .as_ref()
        .and_then(|project| page_of(project, list, id));
    let Some(page) = page else {
        return;
    };
    if apart {
        editor.open_page_apart(page);
    } else {
        editor.open_page(page);
    }
    if narrow(ui.ctx()) {
        close_over_page(editor);
    }
}

fn act(editor: &mut Editor, list: &'static EditorList, action: ListAction) {
    match action {
        ListAction::New { folder } => new_in(editor, list, &folder),
        ListAction::NewGroup => {
            let parent = editor
                .project
                .as_ref()
                .map(|project| ListRows::new(project, &editor.lists, list).folder_above_groups())
                .unwrap_or_default();
            match rows::new_folder(editor, &parent) {
                Ok(group) => {
                    editor.lists.state(list).made_groups.insert(group.clone());
                    let state = editor.lists.state(list);
                    state.tree.begin_rename(&group, name_of(&group));
                }
                Err(error) => editor.warn(error),
            }
        }
        ListAction::ImportFiles { folder } => import_files(editor, &folder),
        ListAction::ImportFolder { folder } => {
            if let Some(source) = rfd::FileDialog::new()
                .set_title("Import a folder")
                .pick_folder()
            {
                import::begin(editor, SheetPlace::Folder(folder), vec![source]);
            }
        }
        ListAction::Thing(id, action) if list.is_fixed() => {
            let page = editor
                .project
                .as_ref()
                .and_then(|project| page_of(project, list, &id));
            match page {
                Some(page) if action == ThingAction::OpenApart => editor.open_page_apart(page),
                Some(page) => editor.open_page(page),
                None => {}
            }
        }
        ListAction::Thing(path, action) => thing_menu::act(editor, &path, action),
        ListAction::MoveTo(paths) => super::move_to_dialog(editor, paths),
        ListAction::Delete(paths) => deletion::delete(editor, paths),
        ListAction::Duplicate(paths) => {
            row_form::rows::duplicate_marked(editor, list.name(), &paths);
        }
        ListAction::Rename(path) => {
            let index = editor.project.as_ref().map(|project| project.files.index());
            if index.is_some_and(|index| index.is_content(&path)) {
                naming::begin(editor, &path);
                return;
            }
            match fixed_place(&path) {
                Some(reason) => {
                    let name = editor.name_of(&path);
                    editor.warn(format!("{name} stays: {reason}"));
                }
                None => {
                    let state = editor.lists.state(list);
                    state.tree.begin_rename(&path, name_of(&path));
                }
            }
        }
        ListAction::ShowFolder(folder) => {
            if let Some(project) = &editor.project {
                let _ = opener::open(project.root.join(folder));
            }
        }
        ListAction::Copy(paths) => {
            editor.lists.copied = paths;
        }
        ListAction::Paste { folder } => {
            let copied = editor.lists.copied.clone();
            let into = super::group_in_open_list(editor, &folder);
            let label = format!("Paste {} into {into}", copied.len());
            match rows::copy_into(editor, &copied, &folder, label) {
                Ok(copies) => editor.lists.state(list).tree.select(copies),
                Err(error) => editor.warn(error),
            }
        }
        ListAction::FoldAll(fold) => {
            let groups = editor
                .project
                .as_ref()
                .map(|project| ListRows::new(project, &editor.lists, list).groups())
                .unwrap_or_default();
            let state = editor.lists.state(list);
            state.folded = if fold { groups } else { BTreeSet::new() };
        }
    }
}

fn keys(editor: &mut Editor, ui: &mut Ui, list: &'static EditorList) {
    if list.is_fixed() {
        return;
    }
    let marked = editor.lists.marked(list).to_vec();
    let pressed = ui.input_mut(|i| {
        [
            EditorKey::Rename,
            EditorKey::Duplicate,
            EditorKey::Delete,
            EditorKey::Copy,
            EditorKey::Paste,
        ]
        .into_iter()
        .find(|key| key.consume(i))
    });
    let action = match (pressed, marked.as_slice()) {
        (Some(EditorKey::Rename), [one]) => ListAction::Rename(one.clone()),
        (Some(EditorKey::Duplicate), [one]) => {
            ListAction::Thing(one.clone(), ThingAction::Duplicate)
        }
        (Some(EditorKey::Duplicate), [_, _, ..]) => ListAction::Duplicate(marked),
        (Some(EditorKey::Delete), [_, ..]) => ListAction::Delete(marked),
        (Some(EditorKey::Copy), [_, ..]) => ListAction::Copy(marked),
        (Some(EditorKey::Paste), _) if !editor.lists.copied.is_empty() => ListAction::Paste {
            folder: current_folder(editor),
        },
        _ => return,
    };
    act(editor, list, action);
}

/// Draws the main menu: every section with its lists and pages, a press on each opening it.
pub(crate) fn main_menu(editor: &mut Editor, ui: &mut Ui) -> Vec<ShownSection> {
    if holds_still(editor) {
        ui.disable();
    }
    let open = open_entry(editor);
    let index = editor.project.as_ref().map(|project| project.files.index());
    let sections: Vec<(EditorSection, Vec<&'static EditorList>)> = EditorSection::VARIANTS
        .iter()
        .map(|section| (*section, section.lists().collect()))
        .collect();
    let drawn: Vec<MenuSection> = sections
        .iter()
        .map(|(section, lists)| MenuSection {
            icon: section.icon().icon,
            title: section.title(),
            entries: (lists.iter())
                .map(|list| MenuEntry {
                    title: list.title,
                    count: (index.as_ref())
                        .filter(|_| list.page().is_none())
                        .map(|index| list.count(index)),
                    open: *list == open,
                })
                .collect(),
        })
        .collect();
    let ringed = shell::stopped_at(ui.ctx(), EditorRegion::Menu);
    let responses = ui::main_menu::show(ui, &drawn, ringed);
    drop(index);
    let mut pressed = None;
    let shown = sections
        .iter()
        .zip(drawn.iter().zip(&responses))
        .map(|((section, lists), (drawn, responses))| ShownSection {
            title: section.title(),
            entries: (lists.iter().zip(drawn.entries.iter().zip(responses)))
                .map(|(list, (entry, response))| {
                    if response.clicked() {
                        pressed = Some(*list);
                    }
                    ShownMenuEntry {
                        title: entry.title,
                        count: entry.count,
                        lit: entry.open,
                        rect: response.rect,
                    }
                })
                .collect(),
        })
        .collect();
    if let Some(list) = pressed {
        press_list(editor, ui.ctx(), list);
    }
    shown
}

pub(crate) fn told(editor: &Editor, ctx: &egui::Context) -> Option<EditorListShown> {
    let project = editor.project.as_ref()?;
    if editor.lists.shows_scene() || !is_shown(editor, ctx) {
        return None;
    }
    let head = shown::pass(ctx).list_head?;
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    let list = open_list(editor);
    let rows = ListRows::new(project, &editor.lists, list);
    Some(EditorListShown {
        name: list.name().to_owned(),
        title: list.title.to_owned(),
        count: list.count(&project.files.index()),
        filter: editor.lists.filter.trim().to_owned(),
        only_unused: editor.lists.only_unused,
        only_with_problems: editor.lists.only_with_problems,
        groups: rows.groups().into_iter().collect(),
        filter_rect: at(head.filter),
        table: head.table.map(at),
        new: head.new.map(at),
        chips: head
            .chips
            .into_iter()
            .map(|(label, on, rect)| EditorListChip {
                label: label.to_owned(),
                on,
                rect: at(rect),
            })
            .collect(),
    })
}
