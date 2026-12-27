//! The list panel: the open list under its title, its filter and its buttons, or the things in
//! the area in front.

use std::collections::BTreeSet;

use engine::core::content::name_of;
use engine::core::gui;
use engine::systems::probe::{EditorListChip, EditorListShown, EditorRegion};
use strum::VariantArray;
use ui::egui::text::LayoutJob;
use ui::egui::{self, Align, Id, Layout, Ui};
use ui::face::TextRole;
use ui::glyph::Mark;
use ui::{chip, controls, ends, ink, input, link, words};

use super::source::{ListAction, ListRows, new_label, pictured, said_in_place};
use super::{
    EditorList, EditorSection, ListedThings, current_folder, list_of_kind, new_file, open_list,
    page_of, show_list, show_scene, show_section,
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
use crate::scenes::WindowMenu;
use crate::shell;
use crate::shown::{self, ShownSection};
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
    if narrow(ctx) {
        editor.lists.over_page
    } else {
        !editor.lists.folded
    }
}

/// A press on `section` of the rail: opens the list last open in it, or folds the panel away when
/// that is what shows.
pub fn press_section(editor: &mut Editor, ctx: &egui::Context, section: EditorSection) {
    let lit = is_shown(editor, ctx) && !editor.lists.scene && editor.lists.section == section;
    if lit && narrow(ctx) {
        editor.lists.over_page = false;
    } else if lit {
        editor.lists.folded = true;
    } else {
        show_section(editor, section);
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
            show_section(editor, EditorSection::World);
        }
        ui.add(egui::Label::new(TextRole::Section.job(&name, ink::RUBRIC)).truncate());
    });
    ui.add_space(4.0);
    area::left(editor, ui, bundle);
}

fn list(editor: &mut Editor, ui: &mut Ui) {
    let list = open_list(editor);
    title(editor, ui, list);
    ui.add_space(2.0);
    let entered = filter_row(editor, ui, list);
    ui.add_space(2.0);
    buttons_row(editor, ui, list);
    ui.add_space(4.0);
    let shown = rows_of(editor, ui, list, entered);
    act_on(editor, ui, list, shown);
}

fn title(editor: &mut Editor, ui: &mut Ui, list: &'static EditorList) {
    let Some(project) = &editor.project else {
        return;
    };
    let index = project.files.index();
    let count = words::thousands(list.count(&index));
    let mut picked = None;
    let others: Vec<&'static EditorList> = list.section.lists().collect();
    ui.horizontal(|ui| {
        if others.len() == 1 {
            let title = ui.label(titled(list.title, &count));
            shown::list_head(ui.ctx(), |head| head.title = title.rect);
        } else {
            let button = egui::Button::new(titled(list.title, &count))
                .right_text(Mark::CaretDown.text(11.0).color(ink::INK2))
                .frame_when_inactive(false)
                .stroke(egui::Stroke::NONE);
            let response = ui.add(button);
            shown::list_head(ui.ctx(), |head| head.title = response.rect);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::ComboBox,
                    true,
                    format!("{}, {count}: another list", list.title),
                )
            });
            editor.open_asked(WindowMenu::Lists, &response);
            egui::Popup::menu(&response).show(|ui| {
                ui.set_min_width(230.0);
                for other in &others {
                    let row = controls::lit_line(*other == list, other.title)
                        .right_text(words::thousands(other.count(&index)));
                    if ui.add(row).clicked() {
                        picked = Some(*other);
                    }
                }
            });
        }
        let front = page_in_front(editor).and_then(|page| page.scene().map(str::to_owned));
        if let Some(scene) = front {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let name = editor.name_of(&scene);
                if controls::button(ui, words::clip(&format!("In {name}"), 16))
                    .on_hover_text(format!("The things in {name}"))
                    .clicked()
                {
                    show_scene(editor);
                }
            });
        }
    });
    if let Some(picked) = picked {
        show_list(editor, picked);
    }
}

fn titled(title: &str, count: &str) -> LayoutJob {
    let mut job = TextRole::Section.job(title, ink::RUBRIC);
    job.append(count, 8.0, TextRole::Small.format(ink::INK3));
    job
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
        ListedThings::Pages | ListedThings::Rules | ListedThings::Defaults => {}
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
        names,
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
    let named = names.of(project);
    let filter = lists.filter.trim().to_owned();
    let (problems, unused) = (lists.only_with_problems, lists.only_unused);
    let folded = lists.state(list).folded.clone();
    let mut rows = ListRows::new(project, lists, list, named).with_pictures(
        ui.ctx(),
        &mut form.thumbnails,
        &mut form.renders,
    );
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
                .map(|project| {
                    ListRows::new(project, &editor.lists, list, Default::default())
                        .folder_above_groups()
                })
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
                .map(|project| {
                    ListRows::new(project, &editor.lists, list, Default::default()).groups()
                })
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

/// Draws the rail of the sections, a press on each opening its lists.
pub(crate) fn rail(editor: &mut Editor, ui: &mut Ui) -> Vec<ShownSection> {
    if holds_still(editor) {
        ui.disable();
    }
    let lit = is_shown(editor, ui.ctx()).then(|| editor.lists.section());
    let entries: Vec<ui::rail::RailEntry> = EditorSection::VARIANTS
        .iter()
        .map(|section| ui::rail::RailEntry {
            icon: section.icon().icon,
            label: section.title(),
        })
        .collect();
    let at = lit.and_then(|lit| EditorSection::VARIANTS.iter().position(|one| *one == lit));
    let ringed = shell::stopped_at(ui.ctx(), EditorRegion::Rail);
    let drawn = ui::rail::show(ui, &entries, at, 1, ringed);
    for (section, response) in EditorSection::VARIANTS.iter().zip(&drawn) {
        if response.clicked() {
            press_section(editor, ui.ctx(), *section);
        }
    }
    EditorSection::VARIANTS
        .iter()
        .zip(drawn)
        .map(|(section, response)| ShownSection {
            title: section.title(),
            lit: lit == Some(*section),
            rect: response.rect,
        })
        .collect()
}

pub(crate) fn told(editor: &Editor, ctx: &egui::Context) -> Option<EditorListShown> {
    let project = editor.project.as_ref()?;
    if editor.lists.shows_scene() || !is_shown(editor, ctx) {
        return None;
    }
    let head = shown::pass(ctx).list_head?;
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    let list = open_list(editor);
    let rows = ListRows::new(project, &editor.lists, list, Default::default());
    Some(EditorListShown {
        name: list.name().to_owned(),
        title: list.title.to_owned(),
        count: list.count(&project.files.index()),
        filter: editor.lists.filter.trim().to_owned(),
        only_unused: editor.lists.only_unused,
        only_with_problems: editor.lists.only_with_problems,
        groups: rows.groups().into_iter().collect(),
        title_rect: at(head.title),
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
