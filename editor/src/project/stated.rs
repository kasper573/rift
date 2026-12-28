//! What a file states, for an act to change in it. The scene of an area can hold thousands of things
//! where an act changes a few, so of one in hand only those are stated, and only they are read again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use engine::core::content::{RULES_FILE, fields_file, row_pointer, with_content};
use engine::systems::area::AreaDef;
use engine::systems::area::group::CHILDREN;
use engine::systems::area::scene::{self, SceneNode};
use serde_json::{Map, Value};

use super::scene_files::{
    SceneChange, keeps_area_scene, node_of, node_read, node_written, put_scene, scene_file,
    scene_kept_in,
};
use super::{ContentEdit, FileBytes, LeftFiles, Project, json_bytes, read_on};
use crate::doc::ops::{NodePath, SceneOp, follow_through};
use crate::doc::{SceneChanges, node_at, pointer_of};
use crate::views::area::nodes::SceneBundle;

/// Nodes of an area's scene as its file would state them, each by where the file has it: `Null` for
/// one that goes.
pub(super) type StatedNodes = BTreeMap<NodePath, Value>;

/// What a file states. An act that takes a node out of a scene leaves `Null` in its place, so that
/// every other stays where it is.
pub(crate) struct StatedFile {
    /// All of it: of an area's scene in hand only the nodes asked for, and of the rules only the
    /// rows, `Null` in the place of any other.
    pub json: Value,
    parts: StatedParts,
}

/// What of a file is stated.
enum StatedParts {
    Whole,
    /// The nodes asked for as they were stated, and no other.
    Nodes(StatedNodes),
    /// The rows of the rules asked for, each by its table and its place in that, and no other.
    Rows(BTreeSet<(String, usize)>),
}

impl ContentEdit {
    /// What `file` states once this edit is applied, of all that the values at `pointers` are in.
    pub(crate) fn stated<'p>(
        &self,
        project: &Project,
        file: &str,
        pointers: impl IntoIterator<Item = &'p str>,
    ) -> Option<StatedFile> {
        let stated = if file == RULES_FILE {
            self.rows_stated(project, pointers)
        } else {
            self.nodes_stated(project, file, pointers)
        };
        stated.or_else(|| {
            Some(StatedFile {
                json: self.pending_json(&project.files, file)?,
                parts: StatedParts::Whole,
            })
        })
    }

    /// Has `file` state what `stated`, which [`ContentEdit::stated`] gave of it, holds by now.
    pub(crate) fn state(
        &mut self,
        project: &Project,
        file: &str,
        stated: StatedFile,
    ) -> &mut ContentEdit {
        let StatedFile { mut json, parts } = stated;
        let area = scene_kept_in(file);
        let (area, nodes) = match (parts, area) {
            (StatedParts::Nodes(nodes), Some(area)) => (area, nodes),
            (StatedParts::Rows(rows), _) => {
                self.update_rules(&project.files, |rules| {
                    for (table, index) in rows {
                        let now = json.pointer_mut(&row_pointer(&table, index))?.take();
                        let row = rules.rows(&table)?.get(index)?;
                        if *row.fields() != now {
                            rules.restate(&table, index, now)?;
                        }
                    }
                    Some(())
                });
                return self;
            }
            _ => {
                if area.is_some() {
                    take_gone(&mut json);
                }
                return self.write_fields(&project.files, file, &json);
            }
        };
        let now = nodes.into_iter().filter_map(|(at, was)| {
            let now = json.pointer_mut(&pointer_of(&at)).map(Value::take)?;
            (now != was).then_some((at, now))
        });
        let mut now = now.peekable();
        if now.peek().is_some() {
            self.nodes.entry(area.to_owned()).or_default().extend(now);
        }
        self
    }

    /// The bytes `file` holds once this edit is applied: none where it has none by then.
    pub(crate) fn bytes_after(&self, project: &Project, file: &str) -> Option<FileBytes> {
        let stated = scene_kept_in(file).and_then(|area| Some((area, self.nodes.get(area)?)));
        match stated {
            Some((area, nodes)) => {
                let whole = project.whole_stating(self, (area, nodes))?;
                Some(json_bytes(&whole))
            }
            None => self.pending_bytes(&project.files, file),
        }
    }

    /// Whether it leaves `file` as it stands.
    pub(crate) fn leaves(&self, file: &str) -> bool {
        let scene = scene_kept_in(file);
        let is_changed = scene.is_some_and(|bundle| {
            self.nodes.contains_key(bundle)
                || self.scenes.iter().any(|scene| scene.bundle == bundle)
        });
        !is_changed && !self.changes.iter().any(|change| change.file == file)
    }

    /// Has `update` change what `file` states of all that the values at `pointers` are in: nothing
    /// where it gives none.
    pub(crate) fn update_at_places<'p>(
        &mut self,
        project: &Project,
        file: &str,
        pointers: impl IntoIterator<Item = &'p str>,
        update: impl FnOnce(&mut Value) -> Option<()>,
    ) -> Option<()> {
        let mut stated = self.stated(project, file, pointers)?;
        update(&mut stated.json)?;
        self.state(project, file, stated);
        Some(())
    }

    /// The nodes of `file` that the values at `pointers` are in: none where it is no scene of an
    /// area read whole, or this edit writes all of it.
    fn nodes_stated<'p>(
        &self,
        project: &Project,
        file: &str,
        pointers: impl IntoIterator<Item = &'p str>,
    ) -> Option<StatedFile> {
        let area = scene_kept_in(file).filter(|_| keeps_area_scene(file))?;
        if self.changes.iter().any(|change| change.file == file) {
            return None;
        }
        let read = project.read::<AreaDef>(area).ok()?;
        let reader = project.reader();
        let changed = self.scenes.iter().find(|change| change.bundle == area);
        let known = self.nodes.get(area);
        let mut json = unstated(read.scene.len());
        let mut nodes = StatedNodes::new();
        for pointer in pointers {
            let (at, _) = node_of(pointer)?;
            if nodes.contains_key(&at) {
                continue;
            }
            let node = match (known.and_then(|known| known.get(&at)), changed) {
                (Some(node), _) => node.clone(),
                (None, Some(change)) => {
                    let Some(now) = follow_through(&change.changes.moves, &at) else {
                        continue;
                    };
                    node_written(node_at(change.scene.nodes(), &now)?, &change.scope)?
                }
                (None, None) => node_written(node_at(&read.scene, &at)?, reader.scope())?,
            };
            *place_in(&mut json, &read.scene, &at)? = node.clone();
            nodes.insert(at, node);
        }
        Some(StatedFile {
            json,
            parts: StatedParts::Nodes(nodes),
        })
    }

    /// The rows of the rules that the values at `pointers` are in: none where one is in no row.
    fn rows_stated<'p>(
        &self,
        project: &Project,
        pointers: impl IntoIterator<Item = &'p str>,
    ) -> Option<StatedFile> {
        let rules = self.pending_rules(&project.files)?;
        let mut tables = Map::new();
        let mut stated = BTreeSet::new();
        for pointer in pointers {
            let mut steps = pointer.split('/').skip(1);
            let (table, index) = (steps.next()?, steps.next()?.parse::<usize>().ok()?);
            let rows = rules.rows(table)?;
            let row = rows.get(index)?;
            if !stated.insert((table.to_owned(), index)) {
                continue;
            }
            let list = tables.entry(table).or_insert_with(|| unstated(rows.len()));
            *list.get_mut(index)? = row.fields().clone();
        }
        Some(StatedFile {
            json: Value::Object(tables),
            parts: StatedParts::Rows(stated),
        })
    }
}

impl Project {
    /// Has `edit` change the scenes it states nodes of as those say, among the files it leaves: each
    /// node read by itself, and the file whole where one doesn't read so.
    pub(super) fn take_stated(&self, edit: &mut ContentEdit, left: &mut LeftFiles) {
        let stated = std::mem::take(&mut edit.nodes);
        if stated.is_empty() {
            return;
        }
        left.become_those(&self.files.with(&edit.changes));
        for (area, nodes) in stated {
            let change = self.scene_stating(left, edit, (&area, &nodes));
            let whole = change
                .is_none()
                .then(|| self.whole_stating(edit, (&area, &nodes)));
            edit.scenes.retain(|known| known.bundle != area);
            edit.scenes.extend(change);
            if let Some(whole) = whole.flatten() {
                edit.write_fields(&self.files, &scene_file(&area), &whole);
            }
        }
    }

    /// The change that has the scene of the area at the path given state its nodes as given, read
    /// among the files `left`: none where one of them doesn't read.
    fn scene_stating(
        &self,
        left: &LeftFiles,
        edit: &ContentEdit,
        (area, nodes): (&str, &StatedNodes),
    ) -> Option<SceneChange> {
        let reader = &*left.reader;
        let changed = edit.scenes.iter().find(|change| change.bundle == area);
        let (scene, before) = match changed {
            Some(change) if change.scope.same_ids(reader.scope()) => {
                (change.scene.clone(), change.changes.clone())
            }
            Some(_) => return None,
            None => {
                let read = self.read::<AreaDef>(area).ok()?;
                (SceneBundle::Area(read), SceneChanges::default())
            }
        };
        let mut nodes: Vec<(NodePath, &Value)> = (nodes.iter())
            .filter_map(|(at, node)| Some((follow_through(&before.moves, at)?, node)))
            .collect();
        nodes.sort_by(|(a, _), (b, _)| b.cmp(a));
        // The last first, so that one that goes never moves another still to change.
        let ops = nodes.into_iter().map(|(at, node)| {
            if node.is_null() {
                return Some(SceneOp::Remove { at });
            }
            match node_read(node, reader.scope())? {
                SceneNode::Module(node) => Some(SceneOp::Replace { at, node }),
                SceneNode::Group(_) => None,
            }
        });
        let ops: Vec<SceneOp> = ops.collect::<Option<_>>()?;
        let mut nodes = scene.nodes().to_vec();
        let changes = before.then(SceneChanges::made(&mut nodes, ops).ok()?);
        let mut change = SceneChange::of(reader, area, scene.with_nodes(nodes), changes).ok()?;
        let fields = fields_file(area);
        if !edit.changes.iter().any(|written| written.file == fields) {
            return Some(change);
        }
        let mut files = left.files.clone();
        put_scene(&mut files, &change, None);
        let mut left = LeftFiles {
            reader: Arc::new(read_on((reader, &left.files), &files)),
            files,
        };
        self.hold_scenes(
            &self.holding_reader(),
            &mut left,
            std::slice::from_ref(&change),
        );
        change.scene = SceneBundle::Area(left.reader.read::<AreaDef>(area).ok()?);
        Some(change)
    }

    /// All the scene of the area at the path given states once `edit` is applied, its nodes as given.
    fn whole_stating(
        &self,
        edit: &ContentEdit,
        (area, nodes): (&str, &StatedNodes),
    ) -> Option<Value> {
        let changed = edit.scenes.iter().find(|change| change.bundle == area);
        let mut json = match changed {
            Some(change) => {
                let scope = change.scope.clone();
                let written = with_content(scope, || scene::write_nodes(change.scene.nodes()));
                written.0.ok()?
            }
            None => self.files.json_owned(&scene_file(area))?,
        };
        for (at, node) in nodes {
            let now = match changed {
                Some(change) => follow_through(&change.changes.moves, at),
                None => Some(at.clone()),
            };
            if let Some(place) = now.and_then(|at| json.pointer_mut(&pointer_of(&at))) {
                *place = node.clone();
            }
        }
        take_gone(&mut json);
        Some(json)
    }
}

/// `count` nodes or rows, none of them stated.
fn unstated(count: usize) -> Value {
    Value::Array(vec![Value::Null; count])
}

/// The place in `json` of the node at `at` of `nodes`, the groups it is in stated for what of them
/// is.
fn place_in<'j>(json: &'j mut Value, nodes: &[SceneNode], at: &[usize]) -> Option<&'j mut Value> {
    let (&index, within) = at.split_first()?;
    let place = json.as_array_mut()?.get_mut(index)?;
    if within.is_empty() {
        return Some(place);
    }
    let children = nodes.get(index)?.children();
    if place.is_null() {
        let held = (CHILDREN[1..].to_owned(), unstated(children.len()));
        *place = Value::Object(Map::from_iter([held]));
    }
    place_in(place.pointer_mut(CHILDREN)?, children, within)
}

/// Takes every node that goes out of `stated`, a scene or a group as its file states it.
fn take_gone(stated: &mut Value) {
    let nodes = match stated {
        Value::Array(nodes) => Some(nodes),
        group => group.pointer_mut(CHILDREN).and_then(Value::as_array_mut),
    };
    if let Some(nodes) = nodes {
        nodes.retain(|node| !node.is_null());
        nodes.iter_mut().for_each(take_gone);
    }
}
