use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use ui::egui;
use ui::words;

use engine::core::content::over::Said;
use engine::core::content::{Content, ContentFile, ContentScope, FolderReader, table_of};
use engine::core::math::{Pos, Rect};
use engine::core::units::Meters;
use engine::systems::area::group::{self, Flattened, FlattenedOnto, GroupCopy, GroupDef, GroupId};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{self, AreaDef, AreaId, AreaModule, LaidModule};
use ui::egui::Stroke as EStroke;

use super::nodes::StagedGroup;
use super::{AreaFrame, AreaSnapshot, copy_names, nodes, shapes};
use crate::app::Editor;
use crate::names::title_of_file;
use crate::project::{ContentEdit, Project};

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

/// How many times the thing at `path` is placed in the game's scenes, and in how many of
/// them, in words.
pub(crate) fn placed_count(project: &Project, path: &str) -> String {
    let mut scenes = BTreeSet::new();
    let mut placed = 0;
    for usage in project.places_naming(path) {
        if let Some(scene) = crate::project::scene_kept_in(&usage.file) {
            placed += 1;
            scenes.insert(scene.to_owned());
        }
    }
    format!(
        "{placed} placed in {}",
        words::counted(scenes.len(), "area")
    )
}

/// A part of a copy of a saved group picked on the stage: the copy's node, and where the part is
/// in the file of its group.
#[derive(Clone, Debug, PartialEq)]
pub struct CopyPart {
    pub node: String,
    pub part: String,
}

/// The part of the copy at `node` under `ground`, the smallest when several cover it.
pub(crate) fn part_at(frame: &AreaSnapshot, node: &str, ground: Pos<Meters>) -> Option<CopyPart> {
    part_bounds(frame, node)
        .into_iter()
        .filter(|(_, bounds)| bounds.contains(ground))
        .min_by(|(_, a), (_, b)| a.area().total_cmp(&b.area()))
        .map(|(part, _)| CopyPart {
            node: node.to_owned(),
            part,
        })
}

/// The part picked of the copy that alone is selected in the view: none once the selection is
/// anything else.
pub(crate) fn picked_part(
    editor: &Editor,
    view_key: &str,
    frame: &AreaSnapshot,
) -> Option<CopyPart> {
    let part = editor.views.area.view(view_key).copy_part.clone()?;
    let selected = super::selected_parts(editor, &frame.bundle);
    (selected.len() == 1 && selected.contains(&part.node)).then_some(part)
}

/// Outlines the picked part of a copy where it stands.
pub(super) fn overlay_part(
    painter: &egui::Painter,
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
) {
    let Some(part) = picked_part(editor, view_key, frame) else {
        return;
    };
    let covers = part_bounds(frame, &part.node)
        .into_iter()
        .find(|(at, _)| *at == part.part);
    if let Some((_, bounds)) = covers {
        painter.add(egui::Shape::closed_line(
            frame.canvas.outline(bounds.inflate(0.25, 0.25)),
            EStroke::new(2.0, ui::theme::ACCENT),
        ));
    }
}

/// What each part of the copy at `node` covers on the stage, by where the part is in the file of
/// its group.
fn part_bounds(frame: &AreaSnapshot, node: &str) -> Vec<(String, Rect<Meters>)> {
    let mut covers: Vec<(String, Rect<Meters>)> = Vec::new();
    for placed in &frame.picture.placed {
        let (Some((_, part)), true) = (placed.chain.first(), placed.origin == node) else {
            continue;
        };
        let Some(bounds) = shapes::laid_bounds(&placed.module) else {
            continue;
        };
        match covers.iter_mut().find(|(known, _)| known == part) {
            Some((_, known)) => *known = known.union(&bounds),
            None => covers.push((part.clone(), bounds)),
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

/// What `copy` brings to the scene it lies in, where and as it has each, what the copies in its
/// group bring among them.
pub(super) fn brought(reader: &FolderReader, copy: &GroupCopy) -> Vec<AreaModule> {
    let mut found = Vec::new();
    bring(reader, copy, &mut Vec::new(), &mut found);
    found
}

fn bring(
    reader: &FolderReader,
    copy: &GroupCopy,
    within: &mut Vec<GroupId>,
    found: &mut Vec<AreaModule>,
) {
    if within.contains(&copy.based_on) {
        return;
    }
    let group = reader.path_of(copy.based_on);
    let Some(def) = group.and_then(|group| reader.read_so_far::<GroupDef>(group)) else {
        return;
    };
    let Ok(stood) = group::standing_alone(reader.scope(), &def.row, copy) else {
        return;
    };
    within.push(copy.based_on);
    for held in nodes::modules(&stood.children) {
        match held.module {
            AreaModule::Group(inner) => bring(reader, &inner, within, found),
            module => found.push(module),
        }
    }
    within.pop();
}

/// Makes a copy stand alone: a group of its name holding its things as they stand, as one step.
pub fn unpack(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    let bundle = frame.bundle.clone();
    let Some(AreaModule::Group(copy)) = frame.module(node).cloned() else {
        return;
    };
    let Some((group, def)) = (editor.project.as_ref()).and_then(|project| group_of(project, &copy))
    else {
        return;
    };
    let name = (copy.name.clone()).unwrap_or_else(|| title_of_file(&group));
    let mut stood = match group::standing_alone(frame.reader.scope(), &def, &copy) {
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
    let Some((group_path, def)) = group_of(project, &copy) else {
        return;
    };
    let reader = project.reader();
    let scope = reader.scope();
    let mut edit = ContentEdit::new(format!(
        "Change {} for every copy",
        title_of_file(&group_path)
    ));
    let group = nodes::SceneBundle::Group(StagedGroup::of(def.clone()));
    let mut refused = None;
    let mut gone = copy_names::Renamed::default();
    let wrote = group.write_in(&mut edit, &reader, &group_path, |scene| {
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
            let changed = nodes::node(&def.children, &pointer)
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
            gone.follow_in(scene, project, &group_path);
        })?;
        gone.follow(&mut edit, project, &group_path, Some(&bundle))
    });
    let done = match refused {
        Some(why) => Err(why),
        None => wrote.and_then(|()| editor.try_apply(edit)),
    };
    if let Err(why) = done {
        editor.warn(why);
    }
}

/// Whether a copy of the saved group `group`, of the files `reader` reads, brings fog, at any
/// depth: such a copy turns by quarters only.
pub(super) fn brings_fog(content: &Content, reader: &FolderReader, group: GroupId) -> bool {
    let Some(group) = (reader.path_of(group)).and_then(|path| content.by_path::<GroupDef>(path))
    else {
        return false;
    };
    let brought = group::flatten_group(content, group, Pos::origin(), &|_| true, &mut Vec::new());
    (brought.modules.iter()).any(|placed| matches!(placed.module, LaidModule::Fog(_)))
}

/// The saved group `copy` is of, by its path, as its file reads now.
fn group_of(project: &Project, copy: &GroupCopy) -> Option<(String, Arc<GroupDef>)> {
    let path = project.reader().path_of(copy.based_on)?.to_owned();
    let def = project.read::<GroupDef>(&path).ok()?;
    Some((path, def))
}

/// Why laying a copy of `group` in `bundle` is refused, when it would end up inside itself: the
/// chain of what holds what.
pub fn holds_itself(project: &Project, bundle: &str, group: &str) -> Option<String> {
    if table_of(bundle) != Some(GroupDef::TABLE) {
        return None;
    }
    let chain = chain_to(project, group, bundle, &mut HashSet::new())?;
    let names: Vec<String> = std::iter::once(bundle)
        .chain(chain.iter().map(String::as_str))
        .map(title_of_file)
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
