use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use ui::egui;
use ui::words;

use engine::core::content::over::Said;
use engine::core::content::{Content, ContentFile, ContentScope, FolderReader, name_of, table_of};
use engine::core::math::{Pos, Rect};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::group::{self, Flattened, FlattenedOnto, GroupCopy, GroupDef, GroupId};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{self, AreaDef, AreaId, AreaModule};
use ui::egui::{Stroke as EStroke, Vec2};

use super::nodes::StagedGroup;
use super::{AreaFrame, AreaSnapshot, copy_names, nodes, shapes};
use crate::app::Editor;
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::project::{ContentEdit, Project, RowSelection};
use crate::tabs::file_title;

/// What each copy of a scene covers on the map, by its node's pointer: the modules it brings, placed.
pub(crate) fn copy_bounds(placed: &[Flattened]) -> HashMap<String, Rect<Meters>> {
    let mut out: HashMap<String, Rect<Meters>> = HashMap::new();
    for placed in placed {
        if placed.chain.is_empty() {
            continue;
        }
        let Some(bounds) = shapes::laid_bounds(&placed.module) else {
            continue;
        };
        out.entry(placed.origin.clone())
            .and_modify(|known| *known = known.union(&bounds))
            .or_insert(bounds);
    }
    out
}

/// How many copies of a saved group stand in each area that has any, those inside other saved
/// groups counted among them.
pub(crate) fn copies_of(content: &Content, group: GroupId) -> Vec<(AreaId, usize)> {
    content
        .ids::<AreaDef>()
        .filter_map(|area| {
            let mut copies = BTreeSet::new();
            for placed in area::placed(content, area) {
                let through = placed.chain.iter().map(|(_, pointer)| pointer.as_str());
                let path: Vec<&str> = std::iter::once(placed.origin.as_str())
                    .chain(through)
                    .collect();
                for (depth, _) in
                    (placed.chain.iter().enumerate()).filter(|(_, (id, _))| *id == group)
                {
                    copies.insert(path[..=depth].to_vec());
                }
            }
            (!copies.is_empty()).then_some((area, copies.len()))
        })
        .collect()
}

/// How many copies of the saved group at `path` there are, in words.
pub(crate) fn copy_count(content: &Content, path: &str) -> String {
    let Some(group) = content.by_path::<GroupDef>(path) else {
        return String::new();
    };
    let copies = copies_of(content, group);
    let count: usize = copies.iter().map(|(_, count)| count).sum();
    match copies.len() {
        0 => "no copies yet".to_owned(),
        areas => format!(
            "{} in {}",
            if count == 1 {
                "1 copy".to_owned()
            } else {
                format!("{count} copies")
            },
            words::counted(areas, "area")
        ),
    }
}

/// A copy of a saved group worked on where it stands.
#[derive(Clone)]
pub struct PlacedCopy {
    /// The copy's node in the scene that holds it: the area's, or that of the group of the copy
    /// before it.
    pub node: String,
    pub group: String,
    pub at: Pos<Meters>,
    pub turn: Degrees,
    /// The group as its file reads now.
    pub def: Arc<GroupDef>,
}

/// The copies edited in place along `path`, each named by its node's pointer in the scene of
/// the one before; as many as still resolve.
pub(crate) fn resolve_in_place(
    editor: &Editor,
    scene: &[SceneNode],
    path: &[String],
) -> Option<Vec<PlacedCopy>> {
    let Some((top, nested)) = path.split_first() else {
        return Some(Vec::new());
    };
    let project = editor.project.as_ref()?;
    let placed = |scene: &[SceneNode], node: &str| match nodes::module(scene, node)? {
        AreaModule::Group(copy) => PlacedCopy::of(project, node, copy),
        _ => None,
    };
    let mut chain = vec![placed(scene, top)?];
    for node in nested {
        let holder = &chain[chain.len() - 1];
        let Some(mut next) = placed(&holder.def.children, node) else {
            break;
        };
        next.at = holder.at + holder.turn.rotate(next.at.to_vector());
        next.turn = Degrees((next.turn.0 + holder.turn.0).rem_euclid(360.0));
        chain.push(next);
    }
    Some(chain)
}

impl PlacedCopy {
    /// The copy at `node`, `copy`, read among `project`'s files.
    pub fn of(project: &Project, node: &str, copy: &GroupCopy) -> Option<PlacedCopy> {
        let group = project.reader().path_of(copy.based_on)?.to_owned();
        Some(PlacedCopy {
            node: node.to_owned(),
            def: project.read::<GroupDef>(&group).ok()?,
            group,
            at: copy.at,
            turn: copy.turn,
        })
    }
}

pub(crate) struct PartView {
    pub part: String,
    pub module: AreaModule,
    pub bounds: Option<Rect<Meters>>,
    pub nested: Option<String>,
    pub locked: bool,
}

/// The parts of the innermost copy `frame` edits in place, `place`, each where the copy has it.
pub(crate) fn parts_in_place(frame: &AreaFrame, place: &PlacedCopy) -> Vec<PartView> {
    let reader = frame.reader.clone();
    let row = super::scene_tree::place_row(frame);
    let covers = part_bounds(frame);
    let mut out = Vec::new();
    for part in nodes::modules(&place.def.children) {
        let flags = frame.flags.row(&format!("{row}/in{}", part.pointer));
        if flags.hidden.on() {
            continue;
        }
        let nested = match &part.module {
            AreaModule::Group(copy) => reader.path_of(copy.based_on).map(str::to_owned),
            _ => None,
        };
        out.push(PartView {
            bounds: covers.get(part.pointer.as_str()).copied(),
            part: part.pointer,
            module: part.module,
            nested,
            locked: flags.locked.on(),
        });
    }
    out
}

/// What each node of the scene of the innermost copy `frame` edits in place covers there, by its
/// pointer.
fn part_bounds(frame: &AreaFrame) -> HashMap<String, Rect<Meters>> {
    let mut covers: HashMap<String, Rect<Meters>> = HashMap::new();
    let Some((top, nested)) = frame.in_place.split_first() else {
        return covers;
    };
    for placed in &frame.picture.placed {
        let inside = placed.origin == top.node
            && placed.chain.len() > nested.len()
            && (placed.chain.iter().zip(nested)).all(|((_, at), next)| *at == next.node);
        if !inside {
            continue;
        }
        if let Some(bounds) = shapes::laid_bounds(&placed.module) {
            covers
                .entry(placed.chain[nested.len()].1.clone())
                .and_modify(|known| *known = known.union(&bounds))
                .or_insert(bounds);
        }
    }
    covers
}

/// What a copy read among `reader`'s paths covers once `content` lays out the group it is of.
pub(super) fn copy_covers(
    content: &Content,
    reader: &FolderReader,
    copy: &GroupCopy,
) -> Option<Rect<Meters>> {
    let loaded =
        engine::core::content::rescoped(copy, reader.scope(), &ContentScope::of(content)).ok()?;
    let node = SceneNode::from(loaded);
    let onto = FlattenedOnto {
        bounds: Rect::zero(),
        terrains: None,
    };
    let flattening = group::flatten(content, std::slice::from_ref(&node), onto, &mut Vec::new());
    let bounds = flattening
        .modules
        .iter()
        .filter_map(|placed| shapes::laid_bounds(&placed.module))
        .reduce(|a, b| a.union(&b));
    Some(bounds.unwrap_or_else(|| shapes::cell_rect(copy.at)))
}

fn start_in_place(editor: &mut Editor, view_key: &str, area_key: &str, node: &str) {
    let Some(read) = nodes::bundle_of(editor, area_key) else {
        return;
    };
    let Some(AreaModule::Group(copy)) = nodes::module(read.nodes(), node) else {
        return;
    };
    let Some(group) = editor
        .reader()
        .and_then(|reader| reader.path_of(copy.based_on).map(str::to_owned))
    else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    view.in_place = vec![node.to_owned()];
    view.select_mode();
    editor.selection = RowSelection::row(GroupDef::TABLE, &group);
}

pub(crate) fn edit_in_place(editor: &mut Editor, view_key: &str, frame: &AreaFrame, node: &str) {
    start_in_place(editor, view_key, &frame.bundle, node);
}

pub(crate) fn enter_nested(editor: &mut Editor, view_key: &str, part: &str, group: &str) {
    editor
        .views
        .area
        .view_mut(view_key)
        .in_place
        .push(part.to_owned());
    editor.selection = RowSelection::row(GroupDef::TABLE, group);
}

/// The nodes of `group` selected while it is edited in place.
pub(crate) fn selected_in_place(editor: &Editor, group: &str) -> Vec<String> {
    if editor.selection.table != GroupDef::TABLE
        || !editor.selection.keys.iter().any(|k| k == group)
    {
        return Vec::new();
    }
    editor.selection.parts.clone()
}

pub(crate) fn overlay_in_place(
    editor: &Editor,
    painter: &egui::Painter,
    frame: &AreaFrame,
    place: &PlacedCopy,
) {
    let canvas = &frame.canvas;
    let parts = parts_in_place(frame, place);
    let extent = parts
        .iter()
        .filter_map(|part| part.bounds)
        .reduce(|a, b| a.union(&b))
        .or_else(|| frame.module_bounds(&place.node));
    if let Some(bounds) = extent {
        painter.add(egui::Shape::closed_line(
            canvas.outline(bounds.inflate(0.5, 0.5)),
            EStroke::new(
                2.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 180),
            ),
        ));
    }
    let selected = selected_in_place(editor, &place.group);
    for part in parts {
        let Some(bounds) = part.bounds else {
            continue;
        };
        let is_selected = selected.contains(&part.part);
        let color = super::overlays::color_of(&part.module);
        let width = if is_selected { 2.0 } else { 1.0 };
        painter.add(egui::Shape::closed_line(
            canvas.outline(bounds),
            EStroke::new(width, color),
        ));
        let text = match &part.nested {
            Some(nested) => format!("{nested} (double-click to open)"),
            None => shapes::label(&part.module, frame.reader.as_ref()),
        };
        painter.text(
            canvas.rect(bounds).min + Vec2::new(2.0, 1.0),
            egui::Align2::LEFT_TOP,
            text,
            egui::FontId::proportional(11.0),
            color,
        );
    }
}

pub(crate) fn move_parts_in_place(
    editor: &mut Editor,
    frame: &AreaFrame,
    place: &PlacedCopy,
    parts: &[String],
    dx: f64,
    dy: f64,
) {
    let local = Degrees(-place.turn.0).rotate(engine::core::math::Offset::new(dx, dy));
    let (bx, by) = (local.x, local.y);
    let count = copy_count(&frame.content, &place.group);
    let reader = frame.reader.clone();
    nodes::change_scene(editor, &place.group, |scene| {
        for part in parts {
            scene.module_mut(part)?.shift(bx, by);
        }
        let what = shapes::nodes_label(scene, parts, reader.as_ref())?;
        Some(format!(
            "{what} moved in {} · {count}",
            name_of(&place.group)
        ))
    });
}

/// Makes a copy stand alone: a group of its name holding its things as they stand, as one step.
pub fn unpack(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    let bundle = frame.bundle.clone();
    let Some(AreaModule::Group(copy)) = frame.module(node).cloned() else {
        return;
    };
    let Some(place) = editor
        .project
        .as_ref()
        .and_then(|project| PlacedCopy::of(project, node, &copy))
    else {
        return;
    };
    let name = (copy.name.clone()).unwrap_or_else(|| name_of(&place.group).to_owned());
    let mut stood = match group::standing_alone(frame.reader.scope(), &place.def, &copy) {
        Ok(stood) => stood,
        Err(errors) => {
            let why = errors
                .first()
                .map_or_else(String::new, |error| error.problem.to_string());
            editor.warn(format!("{name} can't stand alone: {why}"));
            return;
        }
    };
    stood.name = Some(name.clone());
    if let Some(ground) = super::reuse::ground_under(frame, copy.at) {
        nodes::raise(&mut stood.children, ground);
    }
    let applied = nodes::change_scene(editor, &bundle, |scene| {
        scene.replace(node, SceneNode::Group(stood))?;
        Some(format!("{name} stands alone"))
    });
    if applied {
        nodes::select(editor, &bundle, vec![node.to_owned()]);
        editor.tell(format!(
            "{name} stands alone; Ctrl Z has it follow its group again"
        ));
    }
}

/// Puts all the copy at `node` says of its own into its group's file, as one step: every copy has
/// it from there, but one that says something else there itself.
pub fn change_for_every_copy(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    let bundle = frame.bundle.clone();
    let Some(AreaModule::Group(copy)) = frame.module(node).cloned() else {
        return;
    };
    let (Some(project), Some(read)) = (editor.project.as_ref(), nodes::bundle_of(editor, &bundle))
    else {
        return;
    };
    let Some(place) = PlacedCopy::of(project, node, &copy) else {
        return;
    };
    let reader = project.reader();
    let scope = reader.scope();
    let mut edit = ContentEdit::new(format!(
        "Change {} for every copy",
        file_title(&place.group)
    ));
    let group = nodes::SceneBundle::Group(StagedGroup::of(place.def.clone()));
    let mut refused = None;
    let mut gone = copy_names::Renamed::default();
    let wrote = group.write_in(&mut edit, &reader, &place.group, |scene| {
        let mut left_out = Vec::new();
        let mut named = Vec::new();
        nodes::walk(scene.nodes(), &mut |pointer, node| match node
            .name()
            .and_then(|name| copy.own.get(name))
        {
            Some(Said::TakenOff) => left_out.push(pointer.to_owned()),
            Some(Said::Differs(own)) => named.push((pointer.to_owned(), own)),
            None => {}
        });
        for (pointer, own) in named {
            let changed = nodes::node(&place.def.children, &pointer)
                .and_then(SceneNode::as_module)
                .map(|part| part.with_own(scope, &[own]));
            match changed {
                Some(Ok(mut part)) => {
                    nodes::stand_on_stage(&mut part);
                    if let Some(module) = scene.module_mut(&pointer) {
                        *module = part;
                    }
                }
                Some(Err(error)) => refused = Some(error.problem.to_string()),
                None => {}
            }
        }
        nodes::SceneTree::new(scene).remove(&left_out);
        gone = copy_names::Renamed::between(group.nodes(), scene.nodes(), scene.moves());
    });
    let wrote = wrote.and_then(|()| {
        read.write_in(&mut edit, &reader, &bundle, |scene| {
            if let Some(AreaModule::Group(copy)) = scene.module_mut(node) {
                copy.own.clear();
            }
            gone.follow_in(scene, project, &place.group);
        })?;
        gone.follow(&mut edit, project, &place.group, Some(&bundle))
    });
    let done = match refused {
        Some(why) => Err(why),
        None => wrote.and_then(|()| editor.try_apply(edit)),
    };
    if let Err(why) = done {
        editor.warn(why);
    }
}

pub(crate) fn replace_dialog(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    let placed = match frame.module(node) {
        Some(AreaModule::Group(copy)) => frame.reader.path_of(copy.based_on),
        _ => None,
    };
    editor.dialogs.push(ModalDialog::PickRow(PickRowDialog {
        title: format!("Replace {} with", placed.map_or("the copy", file_title)),
        table: GroupDef::TABLE.to_owned(),
        search: String::new(),
        picked: None,
        options: Vec::new(),
        then: PickRowThen::ReplaceGroup {
            area: frame.bundle.clone(),
            node: node.to_owned(),
        },
    }));
}

/// Has the copy at `node` follow the saved group at `replacement`, keeping what it says of parts
/// that group has as well.
pub(crate) fn replace_with(editor: &mut Editor, bundle: &str, node: &str, replacement: &str) {
    let (Some(reader), Some(Ok(def))) = (editor.reader(), editor.read::<GroupDef>(replacement))
    else {
        return;
    };
    let Some(new_id) = reader.id_of::<GroupDef>(replacement) else {
        return;
    };
    let mut dropped = 0;
    let applied = nodes::change_scene(editor, bundle, |scene| {
        let AreaModule::Group(copy) = scene.module_mut(node)? else {
            return None;
        };
        let old = reader.path_of(copy.based_on)?.to_owned();
        let names: HashSet<&str> = def.names().into_iter().collect();
        let before = copy.own.len();
        copy.based_on = new_id;
        copy.own.retain(|name, _| names.contains(name.as_str()));
        dropped = before - copy.own.len();
        Some(format!(
            "{} replaced with {}",
            file_title(&old),
            file_title(replacement)
        ))
    });
    if applied && dropped > 0 {
        editor.tell(format!(
            "What the copy said of {} is gone: {} has none of that name",
            words::counted(dropped, "part"),
            file_title(replacement)
        ));
    }
}

/// Why laying a copy of `group` in `bundle` is refused, when it would end up inside itself: the
/// chain of what holds what.
pub fn holds_itself(project: &Project, bundle: &str, group: &str) -> Option<String> {
    if table_of(bundle) != Some(GroupDef::TABLE) {
        return None;
    }
    let chain = chain_to(project, group, bundle, &mut HashSet::new())?;
    let names: Vec<&str> = std::iter::once(bundle)
        .chain(chain.iter().map(String::as_str))
        .map(file_title)
        .collect();
    Some(format!("would hold itself: {}", names.join(" › ")))
}

/// The saved groups from `from` down to `target` through copies, both ends included.
fn chain_to(
    project: &Project,
    from: &str,
    target: &str,
    seen: &mut HashSet<String>,
) -> Option<Vec<String>> {
    if from == target {
        return Some(vec![from.to_owned()]);
    }
    if !seen.insert(from.to_owned()) {
        return None;
    }
    let reader = project.reader();
    let def = project.read::<GroupDef>(from).ok()?;
    nodes::modules(&def.children)
        .iter()
        .filter_map(|part| match &part.module {
            AreaModule::Group(copy) => reader.path_of(copy.based_on),
            _ => None,
        })
        .find_map(|placed| {
            let mut chain = chain_to(project, placed, target, seen)?;
            chain.insert(0, from.to_owned());
            Some(chain)
        })
}
