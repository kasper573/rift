//! The things of an area or of a saved group, in the order they are listed and in the groups their
//! maker sorts them into.

use std::borrow::{Borrow, Cow};
use std::io;
use std::sync::Arc;

use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{Error, IgnoredAny, Unexpected};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;

use super::AreaModule;
use super::group::GroupCopy;
use crate::core::content::load::{
    JsonPart, ParseError, attempt, parse_json, parse_value, shape_problem,
};
use crate::core::content::{
    ContentFolder, ContentProblem, ContentScope, FileWriter, FolderReader, PartSpec, Parts,
    SchemaMark, StatedOnce, with_content,
};

pub const SCENE_FILE: &str = "scene.json";

pub const SCENE: PartSpec = PartSpec::File {
    name: "scene",
    exts: &["json"],
};

/// Groups of a scene nest at most this deep.
pub const MAX_GROUP_DEPTH: usize = 16;

/// One node of a scene. A group only sorts what it holds; every other node is a module. The scenes an
/// edit leads through share each of either as long as none changes it or what it holds.
#[derive(Clone)]
pub enum SceneNode {
    Group(Arc<SceneGroup>),
    Module(Arc<AreaModule>),
}

#[derive(Clone, Default)]
pub struct SceneGroup {
    pub name: Option<String>,
    pub children: Vec<SceneNode>,
}

impl SceneNode {
    pub fn group(group: SceneGroup) -> SceneNode {
        SceneNode::Group(Arc::new(group))
    }

    pub fn module(module: AreaModule) -> SceneNode {
        SceneNode::Module(Arc::new(module))
    }

    /// The module the node is: none for a group.
    pub fn as_module(&self) -> Option<&AreaModule> {
        match self {
            SceneNode::Module(module) => Some(module),
            SceneNode::Group(_) => None,
        }
    }

    pub fn as_module_mut(&mut self) -> Option<&mut AreaModule> {
        match self {
            SceneNode::Module(module) => Some(Arc::make_mut(module)),
            SceneNode::Group(_) => None,
        }
    }

    /// The nodes it holds: none for a module.
    pub fn children(&self) -> &[SceneNode] {
        match self {
            SceneNode::Group(group) => &group.children,
            SceneNode::Module(_) => &[],
        }
    }

    pub fn name(&self) -> Option<&str> {
        match self {
            SceneNode::Group(group) => group.name.as_deref(),
            SceneNode::Module(module) => module.name(),
        }
    }

    /// Its name, to change.
    pub fn name_mut(&mut self) -> &mut Option<String> {
        match self {
            SceneNode::Group(group) => &mut Arc::make_mut(group).name,
            SceneNode::Module(module) => Arc::make_mut(module).name_mut(),
        }
    }
}

/// Every node under `nodes`, depth first in tree order, with its JSON pointer in the scene and how
/// many groups hold it.
pub fn walk<'a>(nodes: &'a [SceneNode], visit: &mut impl FnMut(&str, &'a SceneNode, usize)) {
    fn inner<'a>(
        nodes: &'a [SceneNode],
        prefix: &str,
        depth: usize,
        visit: &mut impl FnMut(&str, &'a SceneNode, usize),
    ) {
        for (index, node) in nodes.iter().enumerate() {
            let pointer = format!("{prefix}/{index}");
            visit(&pointer, node, depth);
            inner(
                node.children(),
                &format!("{pointer}/children"),
                depth + 1,
                visit,
            );
        }
    }
    inner(nodes, "", 0, visit);
}

/// Reads the scene of the bundle `parts` holds, reporting every problem with its structure at its
/// node.
pub fn read(scene: &mut Arc<Vec<SceneNode>>, parts: &mut Parts) {
    let Some(file) = parts.required(SCENE) else {
        return;
    };
    let read = parts.json(file, |text| match attempt(|| nodes_in(text)) {
        Some(nodes) => Ok(Read::whole(nodes)),
        None => parse_json::<Vec<StatedOnce>>(text).map(|values| read_each(&values, "")),
    });
    let Some(Read { nodes, problems }) = read else {
        return;
    };
    let read_whole = problems.is_empty();
    let found = if read_whole {
        structure_faults(&nodes, "")
    } else {
        problems.iter().map(told).collect()
    };
    for (pointer, problem) in found {
        parts.json_error(SCENE_FILE, &pointer, problem);
    }
    if read_whole {
        *scene = Arc::new(nodes);
    }
}

pub fn write(scene: &[SceneNode], bundle: &str, writer: &mut FileWriter) -> io::Result<()> {
    let file = scene_file(bundle);
    if !writer.wants(&file) {
        return Ok(());
    }
    writer.json(&file, &scene)
}

/// `nodes` as a scene holds them, in the scope being written in: how nodes travel apart from their
/// file, copied to be pasted elsewhere.
pub fn write_nodes(nodes: &[SceneNode]) -> Result<Value, serde_json::Error> {
    // Through text, since a `Value` holds an f32 widened to the f64 nearest it, which writes far
    // longer than the f32 itself does.
    serde_json::from_str(&serde_json::to_string(nodes)?)
}

/// The nodes `json` holds as a scene does, in the scope being read in; each problem at its pointer.
pub fn read_nodes(json: &Value) -> Result<Vec<SceneNode>, Vec<(String, ContentProblem)>> {
    let nodes = parse_value::<Vec<Value>>(json).map_err(|error| vec![told(&error)])?;
    let read = nodes_of(&nodes, "");
    if read.problems.is_empty() {
        Ok(read.nodes)
    } else {
        Err(read.problems.iter().map(told).collect())
    }
}

fn told(error: &ParseError) -> (String, ContentProblem) {
    (error.pointer.clone(), shape_problem(error))
}

/// The scene of each bundle of `table`, read for the content its modules name.
pub fn json_part(table: &'static str) -> JsonPart {
    JsonPart {
        table,
        name: SCENE_FILE,
        read: read_part,
    }
}

fn read_part(_: &FolderReader, _: &str, value: &Value) -> Result<(), ParseError> {
    nodes_of(&parse_value::<Vec<Value>>(value)?, "");
    Ok(())
}

/// The shape of a scene file.
pub(super) fn shape(settings: &SchemaSettings) -> Value {
    settings
        .clone()
        .into_generator()
        .into_root_schema_for::<Vec<SceneNode>>()
        .to_value()
}

/// The places in the scene of the bundle at `bundle` that players read the names of.
pub(super) fn named_places(folder: &dyn ContentFolder, bundle: &str) -> Vec<String> {
    let bytes = folder.read(&scene_file(bundle)).unwrap_or_default();
    let text = String::from_utf8(bytes).unwrap_or_default();
    let (nodes, _) = with_content(ContentScope::new(), || {
        attempt(|| nodes_in(&text)).unwrap_or_else(|| {
            let held: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
            read_each(&held, "").nodes
        })
    });
    let mut places = Vec::new();
    walk(&nodes, &mut |_, node, _| {
        if let SceneNode::Module(module) = node
            && let AreaModule::Place(place) = module.as_ref()
            && place.shows_name.is_some()
        {
            places.extend(place.name.clone());
        }
    });
    places
}

/// The path of a bundle's scene file.
pub fn scene_file(bundle: &str) -> String {
    format!("{bundle}/{SCENE_FILE}")
}

/// What is wrong with how `nodes`, held at `prefix`, are put together: groups too deep in one
/// another.
pub(super) fn structure_faults(nodes: &[SceneNode], prefix: &str) -> Vec<(String, ContentProblem)> {
    let mut faults = Vec::new();
    walk(nodes, &mut |pointer, node, depth| {
        if depth >= MAX_GROUP_DEPTH && matches!(node, SceneNode::Group(_)) {
            faults.push((
                format!("{prefix}{pointer}"),
                ContentProblem::new(
                    "nested too deep",
                    format!("a group {} deep", depth + 1),
                    format!("groups nested at most {MAX_GROUP_DEPTH} deep"),
                ),
            ));
        }
    });
    faults
}

/// The nodes `values`, held at `prefix`, read in the scope being read in, so the content they name
/// counts as their file's references; each problem at its pointer.
pub(super) fn nodes_of(values: &[Value], prefix: &str) -> Read {
    let whole = attempt(|| nodes_in(&serde_json::to_string(values).ok()?));
    whole.map_or_else(|| read_each(values, prefix), Read::whole)
}

/// The nodes the scene `text` lists: none where anything is wrong with any, which [`read_each`] tells.
///
/// A group is read of the text it holds, each of its nodes as it stands there: read as values, all
/// that lies in groups is copied once for each group around it.
fn nodes_in(text: &str) -> Option<Vec<SceneNode>> {
    let nodes: Vec<&RawValue> = serde_json::from_str(text).ok()?;
    nodes.into_iter().map(|node| node_in(node, 0)).collect()
}

/// The node `node`, within `depth` groups.
fn node_in(node: &RawValue, depth: usize) -> Option<SceneNode> {
    if let Ok(group) = serde_json::from_str::<GroupText>(node.get()) {
        if depth > MAX_GROUP_DEPTH {
            return None;
        }
        let children = group.children.into_iter();
        return Some(SceneNode::group(SceneGroup {
            name: group.name,
            children: children
                .map(|node| node_in(node, depth + 1))
                .collect::<Option<_>>()?,
        }));
    }
    let StatedOnce(value) = serde_json::from_str(node.get()).ok()?;
    Some(SceneNode::module(AreaModule::deserialize(&value).ok()?))
}

/// The nodes `values`, held at `prefix`, read one by one for what is wrong with each.
fn read_each(values: &[impl Borrow<Value>], prefix: &str) -> Read {
    let mut read = Read {
        nodes: Vec::new(),
        problems: Vec::new(),
    };
    for (index, value) in values.iter().enumerate() {
        read_node(value.borrow(), &format!("{prefix}/{index}"), &mut read);
    }
    read
}

pub(super) struct Read {
    pub nodes: Vec<SceneNode>,
    pub problems: Vec<ParseError>,
}

impl Read {
    fn whole(nodes: Vec<SceneNode>) -> Read {
        Read {
            nodes,
            problems: Vec::new(),
        }
    }
}

fn read_node(value: &Value, pointer: &str, read: &mut Read) {
    let within = |error: ParseError| ParseError {
        pointer: format!("{pointer}{}", error.pointer),
        ..error
    };
    let refused = |field: &str, found: &str, expected: &str| ParseError {
        pointer: format!("{pointer}/{field}"),
        inner: serde_json::Error::invalid_value(Unexpected::Other(found), &expected),
    };
    if let Ok(GroupHead::Group(head)) = parse_value::<GroupHead>(value) {
        if head.based_on.is_some() {
            if head.children.is_some() {
                read.problems.push(refused(
                    "children",
                    "things of a copy's own",
                    "none here: a copy's things are in its file",
                ));
                return;
            }
        } else {
            let copys = [("at", &head.at), ("turn", &head.turn), ("own", &head.own)];
            if let Some((field, _)) = copys.into_iter().find(|(_, stated)| stated.is_some()) {
                read.problems.push(refused(
                    field,
                    "a place in a group that is no copy",
                    "none here: only a copy of a saved group has a place of its own",
                ));
                return;
            }
            match parse_value::<GroupNode<Value>>(value) {
                Ok(GroupNode::Group(group)) => {
                    let inner = read_each(&group.children, &format!("{pointer}/children"));
                    read.problems.extend(inner.problems);
                    read.nodes.push(SceneNode::group(SceneGroup {
                        name: group.name,
                        children: inner.nodes,
                    }));
                }
                Err(error) => read.problems.push(within(error)),
            }
            return;
        }
    }
    match parse_value::<AreaModule>(value) {
        Ok(module) => read.nodes.push(SceneNode::module(module)),
        Err(error) => read.problems.push(within(error)),
    }
}

/// An ordinary group as the text of a scene holds it, the nodes in it unread: no other node reads as
/// one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupText<'t> {
    #[serde(rename = "type")]
    _type: GroupType,
    name: Option<String>,
    #[serde(borrow, default)]
    children: Vec<&'t RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum GroupType {
    Group,
}

/// What tells an ordinary group from a copy of a saved one, and what only one of them states.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum GroupHead {
    Group(GroupStates),
}

#[derive(Deserialize)]
struct GroupStates {
    based_on: Option<IgnoredAny>,
    children: Option<IgnoredAny>,
    at: Option<IgnoredAny>,
    turn: Option<IgnoredAny>,
    own: Option<IgnoredAny>,
}

/// An ordinary group as a scene holds it.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
enum GroupNode<Node> {
    Group(GroupFields<Node>),
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "SceneGroup")]
struct GroupFields<Node> {
    /// What it is called in the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("called by what it holds"))]
    name: Option<String>,
    /// The things sorted into it, each standing at its own place.
    #[serde(default = "Vec::<Node>::new", skip_serializing_if = "Vec::is_empty")]
    children: Vec<Node>,
}

impl Serialize for SceneNode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            SceneNode::Group(group) => GroupNode::Group(GroupFields {
                name: group.name.clone(),
                children: group.children.iter().collect(),
            })
            .serialize(serializer),
            SceneNode::Module(module) => module.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SceneNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<SceneNode, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let mut read = nodes_of(std::slice::from_ref(&value), "");
        match (read.problems.pop(), read.nodes.pop()) {
            (None, Some(node)) => Ok(node),
            (problem, _) => Err(D::Error::custom(
                problem.map_or_else(String::new, |problem| problem.inner.to_string()),
            )),
        }
    }
}

impl JsonSchema for SceneNode {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("SceneNode")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({ "anyOf": [
            generator.subschema_for::<GroupNode<SceneNode>>(),
            generator.subschema_for::<AreaModule>(),
        ] })
    }
}

impl From<GroupCopy> for SceneNode {
    fn from(copy: GroupCopy) -> SceneNode {
        SceneNode::module(AreaModule::Group(copy))
    }
}
