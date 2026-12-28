use std::collections::BTreeSet;
use ui::egui;
use ui::form;
use ui::theme;

use engine::core::units::MeterSize;
use ui::controls;
use ui::egui::{Align, Layout, Ui};
use ui::glyph::Mark;

use super::kinds::Armed;
use super::scene_outline::{GROUND, Outline, RowId, parent_id};
use super::scene_tree::{self, SceneAction, SceneKept, SceneRow, SceneSource};
use super::{AreaSnapshot, AreaViewState, TakesKeys, catalogue, nodes, placement, select};
use crate::app::Editor;
use crate::doc::HeldNode;
use crate::keymap::EditorKey;
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::tree::{self, DropAt, TreeSource, TreeState};
use ui::input;

/// The scene's own state in the list panel between frames: the scene graph's tree and its filter.
#[derive(Default)]
pub struct ScenePanel {
    pub tree: TreeState<SceneRow>,
    pub filter: String,
    pub focus_filter: bool,
    /// The rows the tree last showed selected, to tell a pick on the map from one in the tree.
    shown: Vec<String>,
    /// What the rows were last found from.
    pub(crate) kept: SceneKept,
    /// What another part of the view asked of the scene graph, done on its next frame.
    pub queued: Option<SceneAction>,
    /// A folder just made by grouping, with its step, so naming it joins that step.
    grouped: Option<(String, String)>,
    typed: String,
    typed_at: f64,
}

impl ScenePanel {
    /// Has the rows it keeps go where `follow` has them, letting go of those that are gone.
    pub(crate) fn follow(&mut self, follow: &dyn Fn(&str) -> Option<String>) {
        self.tree.follow(follow);
        self.shown = self.shown.iter().filter_map(|row| follow(row)).collect();
        self.grouped = (self.grouped.take()).and_then(|(row, step)| Some((follow(&row)?, step)));
        if let Some(action) = &mut self.queued
            && !action.follow(follow)
        {
            self.queued = None;
        }
    }
}

/// What the scene graph does while the list panel shows something else: what another part of
/// the view asked of it.
pub fn unshown(editor: &mut Editor, view_key: &str) {
    let view = editor.views.area.view_mut(view_key);
    view.takes_keys(TakesKeys::SceneList, false, false);
    if let Some(action) = editor.views.area.view_mut(view_key).scene.queued.take()
        && let Some(snapshot) = AreaSnapshot::for_view(editor, view_key)
    {
        act(editor, view_key, &snapshot, action);
    }
}

/// The scene of a view, in the list panel: its head, its filter, its rows, then what acts on the
/// whole of it.
pub fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    if let Some(action) = editor.views.area.view_mut(view_key).scene.queued.take()
        && let Some(snapshot) = AreaSnapshot::for_view(editor, view_key)
    {
        act(editor, view_key, &snapshot, action);
    }
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        if super::page::on_its_way(editor, view_key) {
            ui.spinner();
        } else {
            ui.label(theme::muted("This bundle doesn't load; Problems says why.").size(12.5));
        }
        return;
    };
    let across = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    let (_, head) = ui.allocate_space(across);
    ui.add_space(4.0);
    filter_row(editor, ui, view_key);
    ui.add_space(4.0);
    let rows = ui.spacing().item_spacing.y + controls::CONTROL_HEIGHT;
    let foot = 4.0 + rows * if snapshot.flags.hidden > 0 { 2.0 } else { 1.0 };
    let room = egui::vec2(
        ui.available_width(),
        (ui.available_height() - foot).max(0.0),
    );
    ui.allocate_ui(room, |ui| {
        ui.set_min_size(room);
        scene_graph(editor, ui, view_key, &snapshot, head);
    });
    footer(editor, ui, view_key, &snapshot);
}

/// The foot of the scene list: how much of it is hidden with the button that shows it again, and
/// the button that groups what is marked.
fn footer(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) {
    let selected = snapshot.selected_in_order(editor);
    let hidden = snapshot.flags.hidden;
    let mut action = None;
    ui.add_space(4.0);
    if hidden > 0
        && controls::marked(ui, Mark::EyeSlash, format!("{hidden} hidden · Show"))
            .on_hover_text("Shows everything again")
            .clicked()
    {
        action = Some(SceneAction::ShowEverything);
    }
    let group = ui.add_enabled_ui(!selected.is_empty(), |ui| {
        controls::marked(ui, Mark::Plus, "Group")
    });
    let hint = format!(
        "Puts the marked rows into a new group ({})",
        EditorKey::Group.name()
    );
    if group.inner.on_hover_text(hint).clicked() {
        action = Some(SceneAction::Group(selected.clone()));
    }
    if let Some(action) = action {
        act(editor, view_key, snapshot, action);
    }
}

/// Groups what is selected in a view, with the caret in the new group's name.
pub(super) fn group_selected(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot) {
    let ids = snapshot.selected_in_order(editor);
    if !ids.is_empty() {
        act(editor, view_key, snapshot, SceneAction::Group(ids));
    }
}

fn filter_row(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let panel = &mut editor.views.area.view_mut(view_key).scene;
    let response = input::search(ui, &mut panel.filter, "Filter the scene", None);
    if std::mem::take(&mut panel.focus_filter) {
        response.request_focus();
    }
    if response.has_focus() && ui.input(|i| EditorKey::Cancel.pressed(i)) {
        panel.filter.clear();
    }
}

/// The rows of the scene that pass the filter, and in `head` how many the filter found.
fn scene_graph(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &AreaSnapshot,
    head: egui::Rect,
) {
    let mut shown = scene_tree::tree_view(editor, &snapshot.bundle);
    let by_sky = super::sky_marks(editor, snapshot);
    let selected = snapshot.selected_in_order(editor);
    let Editor {
        project,
        views,
        clipboard,
        work,
        ..
    } = editor;
    let project = project.as_ref().expect("a project");
    let view = views.area.views.get_mut(view_key).expect("the view");
    let panel = &mut view.scene;
    panel.kept.shares.of(work, ui.ctx(), snapshot);
    let mut source = SceneSource::new(
        project,
        snapshot,
        &selected,
        &panel.filter,
        &mut panel.kept,
        clipboard.is_some(),
    );
    source.by_sky = Some(by_sky);
    if panel.shown != selected {
        match source.rows_for(&selected, &shown.open).as_slice() {
            [one] => panel.tree.reveal(one),
            many => panel.tree.select(many.to_vec()),
        }
        panel.shown = selected.clone();
    }
    let counted = match source.hit_count() {
        Some(hits) => format!("Scene · {hits} found"),
        None => format!("Scene · {}", snapshot.doc.module_count()),
    };
    let heading = egui::UiBuilder::new()
        .max_rect(head)
        .layout(Layout::left_to_right(Align::Center));
    ui.new_child(heading).label(form::section_heading(&counted));
    let mut open = source.open_now(&shown.open);
    let led_otherwise = open != shown.open;
    let empty = snapshot.nodes().is_empty();
    let room = egui::vec2(
        ui.available_width(),
        ui.available_height() - if empty { 90.0 } else { 0.0 },
    );
    let (response, changed) = ui
        .allocate_ui(room, |ui| {
            tree::show(
                ui,
                "scene",
                egui::Id::new(("scene graph", view_key)),
                &mut panel.tree,
                &source,
                &mut open,
            )
        })
        .inner;
    let hovered = ui.ui_contains_pointer();
    let picked = response
        .selected
        .as_deref()
        .map(|rows| source.nodes_of(rows));
    let toggled = response.toggled.map(|row| source.nodes_of(&[row]));
    let dropped = response.dropped.and_then(|(rows, drop)| {
        source.drop_tip(&rows, &drop).ok()?;
        Some((source.nodes_of(&rows), source.landing(&drop).ok()?))
    });
    let marked = panel.tree.selected().to_vec();
    let patch = match marked.as_slice() {
        [one] => source.patch(one).map(|share| share.path.clone()),
        _ => None,
    };
    drop(source);
    view.tree_hover = response.hovered.clone();
    if let Some(nodes) = &picked {
        panel.shown = nodes.clone();
    }
    if (changed || led_otherwise)
        && snapshot.is_of_files(editor)
        && editor.keeps_places_as_filed(&snapshot.bundle)
    {
        shown.open = open;
        editor.remember(|game| {
            game.scene_trees.insert(snapshot.bundle.clone(), shown);
        });
    }
    if empty {
        empty_state(ui);
    }
    if let Some(nodes) = picked {
        snapshot.select(editor, nodes);
    }
    if let Some(row) = response.activated.into_iter().next() {
        act(editor, view_key, snapshot, SceneAction::Open(row));
    }
    if let Some((nodes, landing)) = dropped {
        snapshot.once_told(editor, move |editor, snapshot| {
            let (folder, at) = (&landing.folder, &landing.at);
            if let Err(error) = scene_tree::move_rows(editor, snapshot, &nodes, folder, at) {
                editor.warn(error);
            }
        });
    }
    if let Some((id, typed)) = response.renamed {
        renamed(editor, view_key, snapshot, &id, &typed);
    }
    if let Some(nodes) = toggled {
        act(editor, view_key, snapshot, SceneAction::Hide(nodes));
    }
    if let Some(action) = response.action {
        act(editor, view_key, snapshot, action);
    }
    let view = editor.views.area.view_mut(view_key);
    if view.takes_keys(TakesKeys::SceneList, hovered, response.focused)
        && !ui.ctx().text_edit_focused()
    {
        let marked = Marked {
            rows: marked,
            patch,
        };
        keys(editor, ui, view_key, snapshot, response.focused, marked);
    }
}

/// What is marked in the list: its rows, and the file of the one terrain or liquid marked alone.
struct Marked {
    rows: Vec<String>,
    patch: Option<String>,
}

/// What stands in a list that holds nothing yet.
fn empty_state(ui: &mut Ui) {
    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        ui.label(
            theme::muted("Nothing here yet. Pick a card below, then click or drag on the ground.")
                .size(12.5),
        );
    });
}

fn renamed(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot, id: &str, typed: &str) {
    let grouped = editor
        .views
        .area
        .view_mut(view_key)
        .scene
        .grouped
        .take()
        .filter(|(folder, _)| folder == id);
    let (id, typed) = (id.to_owned(), typed.to_owned());
    snapshot.once_told(editor, move |editor, snapshot| match grouped {
        Some((_, step)) => scene_tree::rename_grouped(editor, snapshot, &id, &typed, &step),
        None => scene_tree::rename(editor, snapshot, &id, &typed),
    });
}

pub(super) fn act(
    editor: &mut Editor,
    view_key: &str,
    snapshot: &AreaSnapshot,
    action: SceneAction,
) {
    if let Some(reason) = editor.project.as_ref().and_then(|p| p.read_only.clone())
        && action.writes()
    {
        editor.warn(reason);
        return;
    }
    if !action.is_on_files() {
        do_act(editor, view_key, snapshot, action);
        return;
    }
    let view_key = view_key.to_owned();
    snapshot.once_told(editor, move |editor, snapshot| {
        do_act(editor, &view_key, snapshot, action);
    });
}

fn do_act(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot, action: SceneAction) {
    let begin_rename = |editor: &mut Editor, id: &str, label: String| {
        let view = editor.views.area.views.get_mut(view_key);
        if let Some(view) = view {
            view.scene.tree.begin_rename(id, &label);
        }
    };
    match action {
        SceneAction::Rename(id) => {
            let label = (snapshot.scene_node(&id)).map(|node| snapshot.node_label(node));
            begin_rename(editor, &id, label.unwrap_or_default());
        }
        SceneAction::GoTo(nodes) => go_to(editor, view_key, snapshot, &nodes),
        SceneAction::Open(row) => open(editor, view_key, snapshot, &row),
        SceneAction::OpenSavedGroup(id) => {
            if let Some(group) = snapshot
                .scene_node(&id)
                .and_then(nodes::copy_of)
                .and_then(|copy| snapshot.reader.path_of(copy.based_on))
            {
                super::run_action(
                    editor,
                    snapshot,
                    super::AreaAction::OpenSavedGroup(group.to_owned()),
                );
            }
        }
        SceneAction::Unpack(id) => placement::unpack(editor, snapshot, &id),
        SceneAction::ReturnWarp(id) => {
            super::run_action(editor, snapshot, super::AreaAction::ReturnWarp(id))
        }
        SceneAction::MoveTo(ids) => move_to_dialog(editor, snapshot, ids),
        SceneAction::Group(ids) => {
            if let Some((id, step)) = scene_tree::group(editor, snapshot, &ids) {
                let label = nodes::bundle_of(editor, &snapshot.bundle)
                    .and_then(|made| nodes::node(made.nodes(), &id)?.name().map(str::to_owned));
                begin_rename(editor, &id, label.unwrap_or_default());
                if let Some(view) = editor.views.area.views.get_mut(view_key) {
                    view.scene.grouped = Some((id, step));
                }
            }
        }
        SceneAction::Ungroup(ids) => {
            if let Some(ids) = snapshot.filed(editor, &ids) {
                scene_tree::ungroup(editor, &snapshot.bundle, &ids);
            }
        }
        SceneAction::Hide(ids) => {
            if let Some(ids) = snapshot.filed(editor, &ids) {
                scene_tree::toggle_hidden(editor, &snapshot.bundle, &ids);
            }
        }
        SceneAction::Copy(ids) => scene_tree::copy_rows(editor, snapshot, &ids),
        SceneAction::Cut(ids) => {
            scene_tree::copy_rows(editor, snapshot, &ids);
            scene_tree::delete_rows(editor, snapshot, &ids);
        }
        SceneAction::Paste => select::pick_up_copied(editor, view_key),
        SceneAction::Duplicate(ids) => scene_tree::duplicate_rows(editor, snapshot, &ids),
        SceneAction::SaveForReuse(ids) => {
            snapshot.select(editor, ids);
            if let Some(fresh) = AreaSnapshot::for_view(editor, view_key) {
                super::run_action(editor, &fresh, super::AreaAction::SaveForReuse);
            }
        }
        SceneAction::Delete(ids) => scene_tree::delete_rows(editor, snapshot, &ids),
        SceneAction::OpenAll | SceneAction::CloseAll => {
            let open = matches!(action, SceneAction::OpenAll);
            let outline = Outline::of(snapshot.nodes(), &snapshot.reader, true);
            let folders: Vec<String> = (outline.folders()).chain([GROUND.to_owned()]).collect();
            editor.remember(|game| {
                let view = game.scene_trees.entry(snapshot.bundle.clone());
                view.or_default().open = if open {
                    folders.iter().cloned().collect()
                } else {
                    BTreeSet::new()
                };
            });
            editor
                .views
                .area
                .view_mut(view_key)
                .scene
                .tree
                .set_open(folders, open);
        }
        SceneAction::ShowEverything => scene_tree::show_everything(editor, &snapshot.bundle),
        SceneAction::PickUp(path) => catalogue::arm(editor, view_key, Armed::File(path)),
        SceneAction::FrameGround(path) => {
            frame_ground(editor.views.area.view_mut(view_key), &path);
        }
    }
}

/// Shows where most of the terrain or the liquid of the file `path` lies: whether the ground has
/// any.
fn frame_ground(view: &mut AreaViewState, path: &str) -> bool {
    let shares = view.scene.kept.shares.last();
    let Some(most) = (shares.iter())
        .find(|share| share.path == path)
        .map(|share| share.most)
    else {
        return false;
    };
    view.camera.frame(most);
    true
}

/// Shows the ground whose row alone is picked in the scene's list: whether one is.
pub(super) fn frame_picked_ground(view: &mut AreaViewState) -> bool {
    let picked = match view.scene.tree.selected() {
        [one] => match RowId::of(one) {
            RowId::Patch(path) => path.to_owned(),
            _ => return false,
        },
        _ => return false,
    };
    frame_ground(view, &picked)
}

/// Opens the row `id`: a building is gone inside of, on the storey of a storey row, a terrain or
/// a liquid opens its file's page, a fold frames what it holds.
fn open(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot, id: &str) {
    match RowId::of(id) {
        RowId::Node(pointer) => select::open(editor, view_key, snapshot, pointer, None),
        RowId::Storey { building, storey } => {
            select::go_inside(editor, view_key, snapshot, building, Some(storey));
        }
        RowId::Patch(path) => editor.open_path(path),
        RowId::Fold => {
            let outline = Outline::of(snapshot.nodes(), &snapshot.reader, true);
            go_to(editor, view_key, snapshot, &outline.nodes_of(id));
        }
        RowId::Ground => {}
    }
}

/// Moves the camera to what the nodes `ids` cover and selects them; with none, frames the area.
fn go_to(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot, ids: &[String]) {
    let bounds = |pointer: &String| {
        if snapshot.module(pointer).is_some() {
            return snapshot.module_bounds(pointer);
        }
        let folder = snapshot.doc.id(pointer)?;
        snapshot
            .doc
            .modules_under(folder)
            .filter_map(|module| snapshot.bounds_of(module))
            .reduce(|a, b| a.union(&b))
    };
    let covered = ids.iter().filter_map(bounds).reduce(|a, b| a.union(&b));
    let covered = covered.or_else(|| ids.is_empty().then(|| snapshot.size().bounds()));
    if let Some(covered) = covered {
        editor.views.area.view_mut(view_key).camera.frame(covered);
    }
    if !ids.is_empty() {
        snapshot.select(editor, ids.to_vec());
    }
}

fn move_to_dialog(editor: &mut Editor, snapshot: &AreaSnapshot, ids: Vec<String>) {
    let folders: Vec<(String, String)> = scene_tree::folders_of(snapshot)
        .into_iter()
        .filter(|(_, row)| {
            !ids.iter()
                .any(|id| row == id || row.starts_with(&format!("{id}/")))
        })
        .collect();
    let title = match ids.as_slice() {
        [one] => format!(
            "Move {} to…",
            snapshot
                .scene_node(one)
                .map(|node| snapshot.node_label(node))
                .unwrap_or_default()
        ),
        many => format!("Move {} rows to…", many.len()),
    };
    let Some(ids) = snapshot.filed(editor, &ids) else {
        return;
    };
    let folders = folders
        .into_iter()
        .filter_map(|(label, folder)| match &*folder {
            "" => Some((label, folder)),
            row => Some((label, snapshot.in_files(editor, row)?)),
        });
    let folders: Vec<(String, String)> = folders.collect();
    editor.dialogs.push(ModalDialog::PickRow(PickRowDialog {
        title,
        table: String::new(),
        search: String::new(),
        picked: None,
        options: folders.iter().map(|(label, _)| label.clone()).collect(),
        then: PickRowThen::MoveNodes {
            bundle: snapshot.bundle.clone(),
            ids,
            folders,
        },
    }));
}

/// Moves the rows `ids` of the scene of `bundle`, by where what is asked of it has them, into the
/// folder labelled `picked` among `folders`.
pub(crate) fn move_into_picked(
    editor: &mut Editor,
    bundle: &str,
    ids: &[String],
    folders: &[(String, String)],
    picked: &str,
) {
    let Some((_, folder)) = folders.iter().find(|(label, _)| label == picked) else {
        return;
    };
    let Some(version) = editor.places_of(bundle) else {
        return;
    };
    let held = |node: &String| HeldNode::new(bundle, node, version);
    let ids: Vec<HeldNode> = ids.iter().map(held).collect();
    let folder = Some(folder).filter(|folder| !folder.is_empty()).map(held);
    let of = bundle.to_owned();
    editor.once_told(bundle, version, move |editor| {
        let snapshot = AreaSnapshot::for_bundle(editor, &of);
        let moved = snapshot.ok_or_else(|| "It isn't there any more".to_owned());
        let moved = moved.and_then(|snapshot| {
            let place = |node: &HeldNode| {
                let place = snapshot.place_of(editor, node);
                place.ok_or_else(|| "It isn't there any more".to_owned())
            };
            let ids = ids.iter().map(place).collect::<Result<Vec<_>, _>>()?;
            let folder = folder.as_ref().map(place).transpose()?;
            let folder = folder.unwrap_or_default();
            scene_tree::move_rows(editor, &snapshot, &ids, &folder, &DropAt::End)
        });
        if let Err(error) = moved {
            editor.warn(error);
        }
    });
}

/// The scene list's keys, while the tree has the keys or the pointer.
fn keys(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &AreaSnapshot,
    focused: bool,
    marked: Marked,
) {
    let input = ui.input(|i| i.clone());
    let pressed = |key: EditorKey| key.pressed(&input);
    // A letter typed while a name is being typed belongs to the name.
    let panel = &editor.views.area.view(view_key).scene;
    let typing = !panel.typed.is_empty() && input.time - panel.typed_at <= TYPING_PAUSE;
    let selected = snapshot.selected_in_order(editor);
    let fixed = !marked.rows.is_empty()
        && marked
            .rows
            .iter()
            .all(|row| matches!(RowId::of(row), RowId::Ground | RowId::Patch(_)));
    // The window hands the clipboard's chords over as events of their own.
    let clipboard = |wanted: fn(&egui::Event) -> bool| input.events.iter().any(wanted);
    let copy = pressed(EditorKey::Copy) || clipboard(|event| matches!(event, egui::Event::Copy));
    let cut = pressed(EditorKey::Cut) || clipboard(|event| matches!(event, egui::Event::Cut));
    let paste =
        pressed(EditorKey::Paste) || clipboard(|event| matches!(event, egui::Event::Paste(_)));
    if fixed {
        let changes = [EditorKey::Rename, EditorKey::Delete, EditorKey::Duplicate];
        let reorders = EditorKey::Reorder.arrow(&input).is_some();
        if copy || cut || reorders || changes.into_iter().any(pressed) {
            editor.warn(scene_tree::GROUND_STAYS);
            return;
        }
    }
    if !typing && let Some(path) = &marked.patch {
        if pressed(EditorKey::ArmUnderPointer) {
            act(
                editor,
                view_key,
                snapshot,
                SceneAction::PickUp(path.clone()),
            );
            return;
        }
        if pressed(EditorKey::FrameSelection) {
            act(
                editor,
                view_key,
                snapshot,
                SceneAction::FrameGround(path.clone()),
            );
            return;
        }
    }
    let action = if pressed(EditorKey::Group) && !selected.is_empty() {
        Some(SceneAction::Group(selected.clone()))
    } else if pressed(EditorKey::Rename) && selected.len() == 1 && marked.rows == selected {
        Some(SceneAction::Rename(selected[0].clone()))
    } else if !typing && !fixed && pressed(EditorKey::FrameSelection) {
        Some(SceneAction::GoTo(selected.clone()))
    } else if !focused {
        None
    } else if cut && !selected.is_empty() {
        Some(SceneAction::Cut(selected.clone()))
    } else if copy && !selected.is_empty() {
        Some(SceneAction::Copy(selected.clone()))
    } else if paste {
        Some(SceneAction::Paste)
    } else if pressed(EditorKey::Duplicate) && !selected.is_empty() {
        Some(SceneAction::Duplicate(selected.clone()))
    } else if pressed(EditorKey::Delete) && !selected.is_empty() {
        Some(SceneAction::Delete(selected.clone()))
    } else {
        None
    };
    if let Some([x, y]) = EditorKey::Reorder.arrow(&input)
        && x == 0
        && !selected.is_empty()
    {
        snapshot.once_told(editor, move |editor, snapshot| {
            scene_tree::reorder_rows(editor, snapshot, &selected, y);
        });
        return;
    }
    if let Some(action) = action {
        act(editor, view_key, snapshot, action);
    } else if focused {
        typeahead(editor, ui, view_key, snapshot, &selected, &input);
    }
}

/// How long after a letter the next one still belongs to the same name.
const TYPING_PAUSE: f64 = 1.0;

/// Typing a name jumps to the next node starting with it; `*` opens every group beside the
/// selected node.
fn typeahead(
    editor: &mut Editor,
    ui: &Ui,
    view_key: &str,
    snapshot: &AreaSnapshot,
    selected: &[String],
    input: &egui::InputState,
) {
    let now = input.time;
    let typed: String = input
        .events
        .iter()
        .filter_map(|event| match event {
            egui::Event::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    if typed.is_empty() || input.modifiers.command || input.modifiers.alt {
        return;
    }
    let mut rows: Vec<(String, String)> = Vec::new();
    let parent = selected.first().map(|id| parent_id(id)).unwrap_or_default();
    let mut siblings = Vec::new();
    let all = typed == "*";
    nodes::walk(snapshot.nodes(), &mut |pointer, node| {
        if all {
            if nodes::is_group(node) && parent_id(pointer) == parent {
                siblings.push(pointer.to_owned());
            }
        } else {
            let name = snapshot.node_label(node);
            rows.push((pointer.to_owned(), name.to_lowercase()));
        }
    });
    let panel = &mut editor.views.area.view_mut(view_key).scene;
    if all {
        panel.tree.set_open(siblings, true);
        return;
    }
    if now - panel.typed_at > TYPING_PAUSE {
        panel.typed.clear();
    }
    panel.typed.push_str(&typed.to_lowercase());
    panel.typed_at = now;
    let wanted = &panel.typed;
    let start = selected
        .first()
        .and_then(|id| rows.iter().position(|(row, _)| row == id))
        .map_or(0, |at| at + usize::from(wanted.chars().count() == 1));
    let found = rows
        .iter()
        .cycle()
        .skip(start)
        .take(rows.len())
        .find(|(_, name)| name.starts_with(wanted))
        .map(|(row, _)| row.clone());
    if let Some(found) = found {
        panel.tree.reveal(&found);
        snapshot.select(editor, vec![found]);
    }
    ui.ctx().request_repaint();
}
