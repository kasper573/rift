use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use engine::core::content::check::RowError;
use engine::core::content::id::LeafKind;
use engine::core::content::{
    ContentFile, ContentScope, FileWriter, FolderReader, ReadRow, Reference, RowCheck, RowNames,
    ThingRef, table_of, with_content,
};
use engine::systems::area::AreaDef;
use engine::systems::area::group::{CHILDREN, GroupDef};
use engine::systems::area::scene::{self, SceneNode};
use engine::systems::{self};

use super::files::{FileBytes, FileChange, FileStamp, ProjectFiles};
use super::journal::JournalOp;
use crate::doc::history::SceneOps;
use crate::doc::ops::{Held, NodePath, SceneOp, follow_through, node_at_mut};
use crate::doc::{SceneChanges, node_at, pointer_of};
use crate::views::area::nodes::{SceneBundle, StagedGroup};

/// A change an edit makes to the scene of a bundle: the bundle as it reads after it, its ids
/// among the paths of `scope`, and the changes that take it back.
#[derive(Clone)]
pub struct SceneChange {
    pub bundle: String,
    pub scene: SceneBundle,
    pub changes: SceneChanges,
    pub scope: ContentScope,
    /// The file it leaves, where writing it takes the files it is laid over as well.
    written: Option<FileBytes>,
}

impl SceneChange {
    /// `bundle` left as `scene` by `changes`, its ids among `reader`'s paths; or why it doesn't
    /// write.
    pub(crate) fn of(
        reader: &FolderReader,
        bundle: &str,
        scene: SceneBundle,
        changes: SceneChanges,
    ) -> Result<SceneChange, String> {
        let written = match &scene {
            SceneBundle::Area(_) => None,
            SceneBundle::Group(group) => Some(group_written(reader, bundle, group)?),
        };
        Ok(SceneChange {
            bundle: bundle.to_owned(),
            scene,
            changes,
            scope: reader.scope().clone(),
            written,
        })
    }
}

impl fmt::Debug for SceneChange {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("SceneChange")
            .field("bundle", &self.bundle)
            .field("changes", &self.changes.undo.len())
            .finish()
    }
}

/// The file the scene of the bundle at `bundle` is kept in: a saved group's own, and a part of an
/// area's.
pub(crate) fn scene_file(bundle: &str) -> String {
    match table_of(bundle) {
        Some(GroupDef::TABLE) => bundle.to_owned(),
        _ => scene::scene_file(bundle),
    }
}

/// The area or the saved group whose scene `file` keeps, where it keeps one.
pub(crate) fn scene_kept_in(file: &str) -> Option<&str> {
    let (_, bundle) = super::files::content_of(file)?;
    (scene_file(bundle) == file).then_some(bundle)
}

/// Whether `file` keeps the scene of an area.
pub(crate) fn keeps_area_scene(file: &str) -> bool {
    scene_kept_in(file).is_some_and(|bundle| table_of(bundle) == Some(AreaDef::TABLE))
}

/// Where the file of `bundle` holds the node at `pointer` of its scene.
pub(crate) fn file_pointer(bundle: &str, pointer: &str) -> String {
    match table_of(bundle) {
        Some(GroupDef::TABLE) => format!("{CHILDREN}{pointer}"),
        _ => pointer.to_owned(),
    }
}

/// Puts the scene `change` leaves into `files` as its scene file, an area's written only once
/// something reads it, the same as `same_as` when it is a scene made again; answers what the file
/// is the same as.
pub(crate) fn put_scene(
    files: &mut ProjectFiles,
    change: &SceneChange,
    same_as: Option<FileStamp>,
) -> FileStamp {
    let file = scene_file(&change.bundle);
    if let Some(bytes) = change.written.clone() {
        return files.project(file, same_as, bytes);
    }
    let (scene, scope, at) = (
        change.scene.clone(),
        change.scope.clone(),
        change.bundle.clone(),
    );
    let bytes = FileBytes::later(move || {
        // The ids were read among these very paths, so each names a file the scope holds.
        nodes_written(&at, scene.nodes(), &scope)
            .expect("a scene writes among the paths its ids were read among")
            .shared()
            .clone()
    });
    files.project(file, same_as, bytes)
}

/// The scene file of the bundle at `bundle` holding `nodes`, their ids among `scope`'s paths.
fn nodes_written(bundle: &str, nodes: &[SceneNode], scope: &ContentScope) -> Option<FileBytes> {
    let mut writer = FileWriter::in_memory();
    with_content(scope.clone(), || scene::write(nodes, bundle, &mut writer))
        .0
        .ok()?;
    let mut files = writer.into_files();
    Some(FileBytes::from(
        files.remove(&scene_file(bundle)).unwrap_or_default(),
    ))
}

fn group_written(
    reader: &FolderReader,
    path: &str,
    group: &StagedGroup,
) -> Result<FileBytes, String> {
    reader
        .write_fields(path, &**group.file())
        .map(|(_, bytes)| FileBytes::from(bytes))
        .map_err(|error| {
            format!(
                "{} does not write: {error}",
                crate::names::title_of_file(path)
            )
        })
}

/// Whether writing the scene that `bytes`, a scene file of the bundle at `bundle`, holds makes
/// the same bytes again, read as `reader` reads `files`.
pub(crate) fn writes_alike(
    files: &ProjectFiles,
    reader: &FolderReader,
    bundle: &str,
    bytes: &FileBytes,
) -> bool {
    let file = scene_file(bundle);
    let held = files.with(&[FileChange::new(file.clone(), Some(bytes.clone()))]);
    let reader = reader.reading(Arc::new(held), &[file]);
    let again = match table_of(bundle) {
        Some(AreaDef::TABLE) => (reader.read::<AreaDef>(bundle).ok())
            .and_then(|area| nodes_written(bundle, &area.scene, reader.scope())),
        Some(GroupDef::TABLE) => (reader.read::<GroupDef>(bundle).ok())
            .map(|group| StagedGroup::of(Arc::new(group)))
            .and_then(|group| group_written(&reader, bundle, &group).ok()),
        _ => None,
    };
    again.is_some_and(|again| again[..] == bytes[..])
}

/// The bundle as `change` leaves it, as the editor keeps reads.
pub(crate) fn scene_read(change: &SceneChange) -> ReadRow {
    let (row_type, row): (TypeId, Arc<dyn Any + Send + Sync>) = match &change.scene {
        SceneBundle::Area(area) => (TypeId::of::<AreaDef>(), area.clone()),
        SceneBundle::Group(group) => (TypeId::of::<GroupDef>(), group.file().clone()),
    };
    ReadRow {
        path: change.bundle.clone(),
        row_type,
        row,
    }
}

/// What a bundle names that named `before`, once `change` is done to its scene, which names nothing
/// but `now` from then on.
pub(crate) fn scene_names(
    before: &RowNames,
    change: &SceneChange,
    now: &[Reference],
) -> Option<RowNames> {
    let read = |nodes: &serde_json::Value| {
        let (_, read) = with_content(change.scope.clone(), || scene::read_nodes(nodes));
        read
    };
    let (left, put) = (read(&left_by(change)?), read(&put_in(change)?));
    let names = |kind: LeafKind, value: &str| {
        let mut now = now.iter();
        now.any(|now| now.kind == kind && now.value == value && now.in_text.is_none())
    };
    let tells = |thing: &ThingRef| now.iter().any(|now| now.in_text.as_ref() == Some(thing));
    let file = scene_file(&change.bundle);
    Some(before.with_part(&file, (&left, &put), names, tells))
}

/// What the scene of the bundle `change` left names and where, read among the files of `reader`:
/// what it named in `before`, each where its node stands now, and what the nodes the change made
/// or changed name. The lines are those of the scene as it was last written.
pub(crate) fn scene_references(
    reader: &FolderReader,
    before: &[Reference],
    change: &SceneChange,
) -> Option<Vec<Reference>> {
    let SceneChanges { moves, touched, .. } = &change.changes;
    let is_touched = |at: &NodePath| touched.iter().any(|touched| at.starts_with(touched));
    let stands = before.iter().filter_map(|reference| {
        let (node, within) = node_of(&reference.pointer)?;
        let now = follow_through(moves, &node).filter(|now| !is_touched(now))?;
        Some((now, within, reference))
    });
    let mut named: Vec<(NodePath, Reference)> = stands
        .map(|(now, within, reference)| {
            let pointer = format!("{}{within}", pointer_of(&now));
            let reference = Reference {
                pointer,
                ..reference.clone()
            };
            (now, reference)
        })
        .collect();
    let file = scene_file(&change.bundle);
    let put = put_in(change)?.to_string();
    for reference in systems::registry().references(reader, &file, &put) {
        let (mut at, within) = node_of(&reference.pointer)?;
        let mut now = touched.get(at.first().copied()?)?.clone();
        now.extend(at.drain(1..));
        let pointer = format!("{}{within}", pointer_of(&now));
        named.push((
            now,
            Reference {
                pointer,
                ..reference
            },
        ));
    }
    named.sort_by(|(a, _), (b, _)| a.cmp(b));
    Some(named.into_iter().map(|(_, reference)| reference).collect())
}

/// The node the place at `pointer` of a scene is in, and what of the pointer lies within the node.
pub(super) fn node_of(pointer: &str) -> Option<(NodePath, &str)> {
    let mut path = NodePath::new();
    let mut rest = pointer;
    loop {
        let from = if path.is_empty() {
            rest.strip_prefix('/')
        } else {
            rest.strip_prefix("/children/")
        };
        let index = from.map(|from| from.split_once('/').map_or(from, |(index, _)| index));
        match (from, index.and_then(|index| index.parse().ok())) {
            (Some(from), Some(at)) => {
                path.push(at);
                rest = &from[index?.len()..];
            }
            _ => return (!path.is_empty()).then_some((path, rest)),
        }
    }
}

/// The nodes `change` made or changed, in the order of their places, as a scene file writes them.
fn put_in(change: &SceneChange) -> Option<serde_json::Value> {
    let nodes = change.changes.touched.iter();
    let nodes = nodes.filter_map(|path| node_at(change.scene.nodes(), path).cloned());
    json_of(change, nodes.collect())
}

/// The nodes `change` took away or changed, as they were, as a scene file writes them.
fn left_by(change: &SceneChange) -> Option<serde_json::Value> {
    let nodes = change.changes.undo.iter().filter_map(|op| match op {
        SceneOp::Insert { node, .. } => Some(node.clone()),
        SceneOp::Replace { node, .. } => Some(SceneNode::Module(node.clone())),
        _ => None,
    });
    json_of(change, nodes.collect())
}

fn json_of(change: &SceneChange, nodes: Vec<SceneNode>) -> Option<serde_json::Value> {
    let (written, _) = with_content(change.scope.clone(), || scene::write_nodes(&nodes));
    written.ok()
}

/// `scene`, read by `was`, as `now` reads it: what of an area's names a file that goes by another id
/// there is read again, as `named` tells what its scene names, and a saved group's scene whole.
pub(crate) fn read_among<'n>(
    scene: SceneBundle,
    named: impl FnOnce() -> Option<Cow<'n, [Reference]>>,
    (was, now): (&FolderReader, &FolderReader),
) -> Option<SceneBundle> {
    if was.scope().same_ids(now.scope()) {
        return Some(scene);
    }
    if let SceneBundle::Group(_) = scene {
        return scene.read_among(was, now).ok();
    }
    let apart = was.scope().numbered_apart(now.scope());
    let named = named()?;
    let naming = named.iter().filter(|reference| match reference.kind {
        LeafKind::Row(table) => apart.contains(&(table, reference.value.clone())),
        _ => false,
    });
    let naming: BTreeSet<NodePath> = naming
        .filter_map(|reference| Some(node_of(&reference.pointer)?.0))
        .collect();
    if naming.is_empty() {
        return Some(scene);
    }
    let mut nodes = scene.nodes().to_vec();
    for at in naming {
        let node = node_at_mut(&mut nodes, &at)?;
        *node = node_read(&node_written(node, was.scope())?, now.scope())?;
    }
    Some(scene.with_nodes(nodes))
}

/// `node`, its ids among `scope`'s paths, as a scene file states it: none for a group.
pub(super) fn node_written(node: &SceneNode, scope: &ContentScope) -> Option<serde_json::Value> {
    node.as_module()?;
    let nodes = std::slice::from_ref(node);
    let written = with_content(scope.clone(), || scene::write_nodes(nodes)).0;
    written.ok()?.as_array_mut()?.pop()
}

/// The node `json` states, its ids among `scope`'s paths.
pub(super) fn node_read(json: &serde_json::Value, scope: &ContentScope) -> Option<SceneNode> {
    let json = serde_json::Value::Array(vec![json.clone()]);
    let read = with_content(scope.clone(), || scene::read_nodes(&json)).0;
    read.ok()?.pop()
}

/// The ops of a step of the history with the files they name by their ids among `scope`: none where
/// one of those isn't there.
pub(crate) fn ops_among(ops: &SceneOps, scope: &ContentScope) -> Option<Vec<SceneOp>> {
    match ops {
        SceneOps::Held { ops, scope: held } if held.same_ids(scope) => Some(ops.clone()),
        SceneOps::Held { ops, scope: held } => rescoped_ops(ops, held, scope),
        SceneOps::Kept(ops) => ops_journaled(ops, scope),
    }
}

/// `ops`, their ids among the paths of `from`, with their ids among those of `to`: none when a
/// node names what `to` no longer holds.
fn rescoped_ops(ops: &[SceneOp], from: &ContentScope, to: &ContentScope) -> Option<Vec<SceneOp>> {
    let node = |node: &SceneNode| -> Option<SceneNode> {
        let json = with_content(from.clone(), || {
            scene::write_nodes(std::slice::from_ref(node))
        })
        .0
        .ok()?;
        with_content(to.clone(), || scene::read_nodes(&json))
            .0
            .ok()?
            .into_iter()
            .next()
    };
    ops.iter()
        .map(|op| {
            Some(match op {
                SceneOp::Insert { at, node: held } => SceneOp::Insert {
                    at: at.clone(),
                    node: node(held)?,
                },
                SceneOp::Replace { at, node: held } => {
                    match node(&SceneNode::Module(held.clone()))? {
                        SceneNode::Module(module) => SceneOp::Replace {
                            at: at.clone(),
                            node: module,
                        },
                        SceneNode::Group(_) => return None,
                    }
                }
                other => other.clone(),
            })
        })
        .collect()
}

/// `ops`, their ids among the paths of `scope`, as the history file keeps them: each node as a scene
/// file writes it. None when a node doesn't write.
pub(crate) fn journal_ops(ops: &[SceneOp], scope: &ContentScope) -> Option<Vec<JournalOp>> {
    let written = |node: &SceneNode| {
        with_content(scope.clone(), || {
            scene::write_nodes(std::slice::from_ref(node))
        })
        .0
        .ok()
    };
    ops.iter()
        .map(|op| {
            Some(match op {
                SceneOp::Insert { at, node } => JournalOp::Insert {
                    at: at.clone(),
                    node: written(node)?,
                },
                SceneOp::Remove { at } => JournalOp::Remove { at: at.clone() },
                SceneOp::Lift { at, held } => JournalOp::Lift {
                    at: at.clone(),
                    held: held.0,
                },
                SceneOp::Land { at, held } => JournalOp::Land {
                    at: at.clone(),
                    held: held.0,
                },
                SceneOp::Replace { at, node } => JournalOp::Replace {
                    at: at.clone(),
                    node: written(&SceneNode::Module(node.clone()))?,
                },
                SceneOp::Rename { at, name } => JournalOp::Rename {
                    at: at.clone(),
                    name: name.clone(),
                },
            })
        })
        .collect()
}

/// The changes the history file keeps as `ops`, their ids among the paths of `scope`: none
/// when a node doesn't read among those paths.
fn ops_journaled(ops: &[JournalOp], scope: &ContentScope) -> Option<Vec<SceneOp>> {
    let read = |node: &serde_json::Value| -> Option<SceneNode> {
        with_content(scope.clone(), || scene::read_nodes(node))
            .0
            .ok()?
            .into_iter()
            .next()
    };
    ops.iter()
        .map(|op| {
            Some(match op {
                JournalOp::Insert { at, node } => SceneOp::Insert {
                    at: at.clone(),
                    node: read(node)?,
                },
                JournalOp::Remove { at } => SceneOp::Remove { at: at.clone() },
                JournalOp::Lift { at, held } => SceneOp::Lift {
                    at: at.clone(),
                    held: Held(*held),
                },
                JournalOp::Land { at, held } => SceneOp::Land {
                    at: at.clone(),
                    held: Held(*held),
                },
                JournalOp::Replace { at, node } => match read(node)? {
                    SceneNode::Module(node) => SceneOp::Replace {
                        at: at.clone(),
                        node,
                    },
                    SceneNode::Group(_) => return None,
                },
                JournalOp::Rename { at, name } => SceneOp::Rename {
                    at: at.clone(),
                    name: name.clone(),
                },
            })
        })
        .collect()
}

/// What breaks the rules a module keeps alone among the nodes `change` made or changed, each at
/// its pointer in the scene file.
pub(crate) fn problems(change: &SceneChange) -> Vec<RowError> {
    let mut check = RowCheck::default();
    for path in &change.changes.touched {
        if let Some(node) = node_at(change.scene.nodes(), path) {
            check_under(
                node,
                file_pointer(&change.bundle, &pointer_of(path)),
                &mut check,
            );
        }
    }
    check.into_errors()
}

fn check_under(node: &SceneNode, pointer: String, check: &mut RowCheck) {
    match node {
        SceneNode::Module(module) => module.check(&pointer, check),
        SceneNode::Group(group) => {
            for (index, child) in group.children.iter().enumerate() {
                check_under(child, format!("{pointer}/children/{index}"), check);
            }
        }
    }
}
