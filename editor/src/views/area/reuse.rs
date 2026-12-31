//! *Save for reuse…*: a saved group made of what is selected, whose first copy takes its place.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use ui::egui::{self, RichText};
use ui::input::InputField;
use ui::{dialog, form, space, theme};

use engine::core::content::{Content, ContentFile, FolderReader, parent_of};
use engine::core::math::{Pos, Rect};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::group::{GroupCopy, GroupDef};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaDef, AreaModule, sixteenth};

use super::{AreaSnapshot, nodes, placement, shapes};
use crate::app::Editor;
use crate::modal::ModalDialog;
use crate::moves::free_path;
use crate::names::title_of_file;
use crate::project::ContentEdit;
use crate::rows;

/// Asks what to call the selection saved for reuse.
pub struct SaveForReuseDialog {
    bundle: String,
    name: String,
    error: Option<String>,
}

/// Asks what to call what is selected, to save it for reuse.
pub(crate) fn ask(editor: &mut Editor, frame: &AreaSnapshot) {
    let Some(name) = proposed_name(editor, frame) else {
        editor.warn("Select what to save for reuse first");
        return;
    };
    editor
        .dialogs
        .push(ModalDialog::SaveForReuse(SaveForReuseDialog {
            bundle: frame.bundle.clone(),
            name,
            error: None,
        }));
}

pub(crate) fn save_for_reuse_dialog(
    editor: &mut Editor,
    ctx: &egui::Context,
    mut asked: SaveForReuseDialog,
) -> Option<SaveForReuseDialog> {
    let mut answer = None;
    dialog::card(ctx, "save for reuse", 420.0, |ui| {
        ui.label(RichText::new("Save for reuse").strong().size(18.0));
        space::group(ui);
        form::kv(ui, "name", |ui| {
            let response = InputField::new(&mut asked.name)
                .hint("what it is, such as Well")
                .show(ui);
            if ui.memory(|memory| memory.focused().is_none()) {
                response.request_focus();
            }
        });
        space::group(ui);
        if let Some(error) = &asked.error {
            ui.colored_label(theme::DANGER, error);
        }
        space::group(ui);
        answer = dialog::AnswerRow::new("Save", crate::modal::CANCEL).show(ui);
    });
    match answer {
        Some(dialog::Answer::Cancel) => return None,
        None => return Some(asked),
        Some(dialog::Answer::Confirm) => {}
    }
    if asked.name.trim().is_empty() {
        asked.error = Some("Give it a name".to_owned());
        return Some(asked);
    }
    let Some(frame) = AreaSnapshot::for_bundle(editor, &asked.bundle) else {
        asked.error = Some(GONE.to_owned());
        return Some(asked);
    };
    let ground = frame.area().heights.clone();
    let foot = foot_of(editor, &frame);
    editor.once_known(&ground, foot.as_slice(), move |editor| {
        if let Err(why) = save_for_reuse(editor, &frame, &asked.name) {
            asked.error = Some(why);
            editor.dialogs.push(ModalDialog::SaveForReuse(asked));
        }
    });
    None
}

const GONE: &str = "What was selected is gone";

/// Where the foot of a saved group made of what is selected would stand.
fn foot_of(editor: &Editor, frame: &AreaSnapshot) -> Option<Pos<Meters>> {
    let own = nodes::bundle_of(editor, &frame.bundle)?;
    let held = held_by(
        own.nodes(),
        &selected_nodes(&selected_in_files(editor, &frame.bundle), own.nodes()),
    );
    let middle = covered(&frame.content, &frame.reader, &held)?.center();
    Some(Pos::new(sixteenth(middle.x), sixteenth(middle.y)))
}

/// Makes a saved group called `name` of what is selected, as one step: a new file beside the bundle
/// being edited holds the selected nodes, or what a selected group holds, and the first copy of it
/// takes their place.
pub fn save_for_reuse(editor: &mut Editor, frame: &AreaSnapshot, name: &str) -> Result<(), String> {
    let bundle = frame.bundle.clone();
    let gone = || GONE.to_owned();
    let own = nodes::bundle_of(editor, &bundle).ok_or_else(gone)?;
    let selected = selected_nodes(&selected_in_files(editor, &bundle), own.nodes());
    let first = selected.first().cloned().ok_or_else(gone)?;
    let mut held = held_by(own.nodes(), &selected);
    let reader = frame.reader.clone();
    let covered = covered(&frame.content, &reader, &held)
        .ok_or("What is selected stands nowhere, so there is nothing to lay again")?;
    let foot: Pos<Meters> = Pos::new(sixteenth(covered.center().x), sixteenth(covered.center().y));
    nodes::move_by(&mut held, -foot.to_vector());
    if let Some(ground) = ground_under(frame, foot) {
        nodes::raise(&mut held, Meters(-ground.0));
    }
    name_apart(&mut held, frame);
    let project = editor.project.as_ref().ok_or_else(gone)?;
    let path = free_path(
        &project.files,
        parent_of(&bundle),
        &format!("{}.{}.json", rows::name_from(name), GroupDef::TABLE),
        &[],
    );
    let made = GroupDef { children: held };
    let mut edit = ContentEdit::new(format!("Save {} for reuse", title_of_file(&path)));
    edit.write_content(project, &path, &made)?;
    let after = project.reader_after(&edit);
    let based_on = after
        .id_of::<GroupDef>(&path)
        .ok_or("The saved group doesn't read where it was made")?;
    let copy = SceneNode::from(GroupCopy {
        name: Some(name.trim().to_owned()),
        based_on,
        at: foot,
        turn: Degrees(0.0),
        own: BTreeMap::new(),
    });
    let read = own.read_among(&reader, &after)?;
    read.write_in(&mut edit, &after, &bundle, |scene| {
        nodes::SceneTree::new(scene).remove(&selected[1..]);
        scene.replace(&first, copy);
    })?;
    editor.try_apply(edit)?;
    editor.select_nodes(&bundle, vec![first]);
    Ok(())
}

/// What saving the selection of `bundle` for reuse would call it: the name of the only thing
/// selected. None where nothing is.
pub(crate) fn proposed_name(editor: &Editor, frame: &AreaSnapshot) -> Option<String> {
    let scene = frame.nodes();
    match selected_nodes(&frame.selected(editor), scene).as_slice() {
        [] => None,
        [only] => nodes::node(scene, only).map(|node| frame.node_label(node)),
        _ => Some(String::new()),
    }
}

/// The nodes at `selected`, or what the only one holds where it is a group.
fn held_by(scene: &[SceneNode], selected: &[String]) -> Vec<SceneNode> {
    let node = |pointer: &String| nodes::node(scene, pointer).cloned();
    match selected {
        [only] => match node(only) {
            Some(SceneNode::Group(group)) => group.children.clone(),
            only => only.into_iter().collect(),
        },
        many => many.iter().filter_map(node).collect(),
    }
}

/// Calls each of `nodes`, however deep, something none of the others is called, since a copy names
/// the things of its group.
fn name_apart(nodes: &mut [SceneNode], frame: &AreaSnapshot) {
    fn each(nodes: &mut [SceneNode], frame: &AreaSnapshot, known: &mut Vec<SceneNode>) {
        for node in nodes {
            let name = frame.node_label(node);
            nodes::set_name(node, nodes::free_name(&name, known));
            known.push(nodes::group(node.name().unwrap_or_default().to_owned()));
            if let SceneNode::Group(group) = node {
                each(&mut Arc::make_mut(group).children, frame, known);
            }
        }
    }
    each(nodes, frame, &mut Vec::new());
}

/// How high the ground lies under `foot`, which the heights a saved group's file gives count from:
/// none on the stage of a saved group, whose heights count so already.
pub(super) fn ground_under(frame: &AreaSnapshot, foot: Pos<Meters>) -> Option<Meters> {
    let in_area = engine::core::content::table_of(&frame.bundle) == Some(AreaDef::TABLE);
    in_area.then(|| frame.area().heights.at_hand().height_at(foot))
}

/// What is selected of the scene of `bundle`, by where the files hold it.
fn selected_in_files(editor: &Editor, bundle: &str) -> HashSet<String> {
    let selected = super::selected_parts_of(editor, bundle).into_iter();
    selected.cloned().collect()
}

/// The nodes of `scene` that are `selected`, in tree order and without any held by another selected group.
fn selected_nodes(selected: &HashSet<String>, scene: &[SceneNode]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    nodes::walk(scene, &mut |pointer, _| {
        let inside_found = found
            .iter()
            .any(|group| pointer.starts_with(&format!("{group}/")));
        if selected.contains(pointer) && !inside_found {
            found.push(pointer.to_owned());
        }
    });
    found
}

/// What the modules among `nodes`, read among `reader`'s paths, cover on the map, through their
/// groups, a copy by what its saved group holds.
pub(super) fn covered(
    content: &Content,
    reader: &FolderReader,
    nodes: &[SceneNode],
) -> Option<Rect<Meters>> {
    nodes::modules(nodes)
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Group(copy) => placement::copy_covers(content, reader, copy),
            module => shapes::bounds(module, None),
        })
        .reduce(|a, b| a.union(&b))
}

pub(crate) fn shift_tree(node: &mut SceneNode, dx: f64, dy: f64) {
    match node {
        SceneNode::Group(group) => {
            for child in &mut Arc::make_mut(group).children {
                shift_tree(child, dx, dy);
            }
        }
        SceneNode::Module(module) => Arc::make_mut(module).shift(dx, dy),
    }
}

/// Where the modules among `nodes` start on the map: the top-left of what they cover.
pub(crate) fn selection_origin(nodes: &[SceneNode]) -> Option<Pos<Meters>> {
    super::nodes::modules(nodes)
        .iter()
        .filter_map(|module| shapes::bounds(&module.module, None))
        .reduce(|a, b| a.union(&b))
        .map(|r| r.min())
}
