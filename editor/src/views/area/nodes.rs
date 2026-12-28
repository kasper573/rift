use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use engine::core::content::{
    ContentFile, ContentProblem, FolderReader, Unreadable, numbered, table_of, with_content,
};
use engine::core::ground::GroundSize;
use engine::core::math::{Offset, Pos};
use engine::core::units::Meters;
use engine::systems::area::group::{GroupCopy, GroupDef};
use engine::systems::area::scene::{self, SceneGroup, SceneNode};
use engine::systems::area::{AreaDef, AreaModule, GROUP_FOOT, GROUP_STAGE};

use super::copy_names::Renamed;
use crate::app::Editor;
use crate::doc::ops::{Held, NodeMove, NodePath, follow_through};
use crate::doc::{HeldNode, SceneEdit, node_at, path_of, pointer_of};
use crate::names::title_of_file;
use crate::project::{ContentEdit, Project, RowSelection};

/// An area or a saved group as the files hold it now, read as the game reads it: a scene graph on
/// a stretch of ground.
#[derive(Clone)]
pub enum SceneBundle {
    Area(Arc<AreaDef>),
    Group(StagedGroup),
}

/// A saved group with its things standing on the ground it is worked on: its file counts them from
/// its foot, which stands in the middle of that ground.
#[derive(Clone)]
pub struct StagedGroup {
    file: Arc<GroupDef>,
    nodes: Arc<Vec<SceneNode>>,
}

impl StagedGroup {
    pub fn of(file: Arc<GroupDef>) -> StagedGroup {
        let mut nodes = file.children.clone();
        move_by(&mut nodes, GROUP_FOOT.to_vector());
        StagedGroup {
            file,
            nodes: Arc::new(nodes),
        }
    }

    fn holding(nodes: Vec<SceneNode>) -> StagedGroup {
        let mut children = nodes.clone();
        move_by(&mut children, -GROUP_FOOT.to_vector());
        StagedGroup {
            file: Arc::new(GroupDef { children }),
            nodes: Arc::new(nodes),
        }
    }

    /// The group as its file holds it.
    pub fn file(&self) -> &Arc<GroupDef> {
        &self.file
    }

    pub fn nodes(&self) -> &[SceneNode] {
        &self.nodes
    }
}

/// Puts `part`, a thing as a saved group's file counts it, on the ground the group is worked on.
pub(crate) fn stand_on_stage(part: &mut AreaModule) {
    part.land(|at| exact(at + GROUP_FOOT.to_vector()));
}

/// Moves every thing of `nodes`, however deep, by `by`.
pub(crate) fn move_by(nodes: &mut [SceneNode], by: Offset<Meters>) {
    for node in nodes {
        match node {
            SceneNode::Group(group) => move_by(&mut group.children, by),
            SceneNode::Module(module) => Arc::make_mut(module).land(|at| exact(at + by)),
        }
    }
}

/// `at` without what adding and taking away wears off a place: a billionth of a metre is far finer
/// than anything is placed.
fn exact(at: Pos<Meters>) -> Pos<Meters> {
    let kept = |length: f64| (length * 1e9).round() / 1e9;
    Pos::new(kept(at.x), kept(at.y))
}

/// Raises by `by` the floors and buildings of `nodes`, however deep, that say how high they lie.
pub(crate) fn raise(nodes: &mut [SceneNode], by: Meters) {
    for node in nodes {
        match node {
            SceneNode::Group(group) => raise(&mut group.children, by),
            SceneNode::Module(module) => match Arc::make_mut(module) {
                AreaModule::Floor(floor) => floor.height = floor.height + by,
                AreaModule::Building(building) => {
                    building.base = building.base.map(|base| base + by);
                }
                _ => {}
            },
        }
    }
}

impl SceneBundle {
    pub fn nodes(&self) -> &[SceneNode] {
        match self {
            SceneBundle::Area(area) => &area.scene,
            SceneBundle::Group(group) => group.nodes(),
        }
    }

    /// The ground the scene stands on, in whole metres.
    pub fn size(&self) -> GroundSize {
        match self {
            SceneBundle::Area(area) => area.size,
            SceneBundle::Group(_) => GROUP_STAGE,
        }
    }

    /// This bundle with `nodes` for its scene.
    pub fn with_nodes(&self, nodes: Vec<SceneNode>) -> SceneBundle {
        match self {
            SceneBundle::Area(area) => SceneBundle::Area(Arc::new(AreaDef {
                scene: Arc::new(nodes),
                ..(**area).clone()
            })),
            SceneBundle::Group(_) => SceneBundle::Group(StagedGroup::holding(nodes)),
        }
    }

    /// This bundle, read by `reader`, with its scene read anew among the paths of `after`: a file an
    /// edit makes or takes away moves the ids of the files listed after it.
    pub fn read_among(
        &self,
        reader: &FolderReader,
        after: &FolderReader,
    ) -> Result<SceneBundle, String> {
        let copied = CopiedNodes::of(reader, self.nodes());
        let nodes = copied.and_then(|copied| copied.read(after).ok());
        let nodes = nodes.ok_or("The scene names what the edit takes away")?;
        Ok(self.with_nodes(nodes))
    }

    /// Whether this is `other` as the same read of its files made it.
    pub fn same(&self, other: &SceneBundle) -> bool {
        match (self, other) {
            (SceneBundle::Area(a), SceneBundle::Area(b)) => Arc::ptr_eq(a, b),
            (SceneBundle::Group(a), SceneBundle::Group(b)) => Arc::ptr_eq(&a.file, &b.file),
            _ => false,
        }
    }

    /// `other`, holding what this does where the two are of the same read of their files.
    pub fn shared_by(&self, other: SceneBundle) -> SceneBundle {
        if self.same(&other) {
            self.clone()
        } else {
            other
        }
    }

    /// Whether `other` is this bundle with the very nodes this one holds.
    pub fn holds(&self, other: &SceneBundle) -> bool {
        self.same(other) && std::ptr::eq(self.nodes(), other.nodes())
    }

    /// Whether `other` holds this very scene, as a bundle whose ground alone was edited does.
    pub fn same_scene(&self, other: &SceneBundle) -> bool {
        match (self, other) {
            (SceneBundle::Area(a), SceneBundle::Area(b)) => Arc::ptr_eq(&a.scene, &b.scene),
            _ => self.same(other),
        }
    }

    /// Writes this bundle at `path` with its scene's nodes changed by `change`, as part of `edit`.
    /// What copies of a saved group say of its things follows the names it gives them.
    pub fn write(
        &self,
        edit: &mut ContentEdit,
        project: &Project,
        path: &str,
        change: impl FnOnce(&mut SceneEdit),
    ) -> Result<(), String> {
        let mut renamed = Renamed::default();
        self.write_in(edit, &project.reader(), path, |scene| {
            change(scene);
            if let SceneBundle::Group(_) = self {
                renamed = Renamed::between(self.nodes(), scene.nodes(), scene.moves());
            }
        })?;
        renamed.follow(edit, project, path, None)
    }

    /// Writes the bundle changed by `change`, its ids those of `reader`'s paths, so it may name
    /// files the same edit makes. The scene goes in as the changes made to it.
    pub fn write_in(
        &self,
        edit: &mut ContentEdit,
        reader: &FolderReader,
        path: &str,
        change: impl FnOnce(&mut SceneEdit),
    ) -> Result<(), String> {
        let mut nodes = self.nodes().to_vec();
        let mut scene = SceneEdit::new(&mut nodes);
        change(&mut scene);
        let changes = scene.finish(reader.scope());
        if !changes.is_empty() {
            edit.change_scene(reader, path, self.with_nodes(nodes), changes)?;
        }
        Ok(())
    }
}

/// The area or saved group at `bundle` as its files read now; `None` when there is no project or no
/// such bundle.
pub(crate) fn read_bundle(
    editor: &Editor,
    bundle: &str,
) -> Option<Result<SceneBundle, Arc<Unreadable>>> {
    read_bundle_in(editor.project.as_ref()?, bundle)
}

/// The area or saved group at `bundle` of `project` as its files read now; `None` when it names
/// neither.
fn read_bundle_in(project: &Project, bundle: &str) -> Option<Result<SceneBundle, Arc<Unreadable>>> {
    Some(match table_of(bundle)? {
        AreaDef::TABLE => project
            .read::<AreaDef>(bundle)
            .or_else(|errors| project.read_so_far::<AreaDef>(bundle).ok_or(errors))
            .map(SceneBundle::Area),
        GroupDef::TABLE => (project.read::<GroupDef>(bundle))
            .map(|group| SceneBundle::Group(StagedGroup::of(group))),
        _ => return None,
    })
}

/// Whether the area or saved group at `bundle` of `project` has been read: the first ask starts
/// reading it in the background.
pub(crate) fn read_yet(project: &Project, bundle: &str) -> bool {
    match table_of(bundle) {
        Some(AreaDef::TABLE) => project.read_soon::<AreaDef>(bundle).is_some(),
        Some(GroupDef::TABLE) => project.read_soon::<GroupDef>(bundle).is_some(),
        _ => true,
    }
}

/// The area or saved group at `bundle`, when it reads.
pub fn bundle_of(editor: &Editor, bundle: &str) -> Option<SceneBundle> {
    read_bundle(editor, bundle)?.ok()
}

/// The area or saved group at `bundle` of `project`, when it reads.
pub(crate) fn bundle_in(project: &Project, bundle: &str) -> Option<SceneBundle> {
    read_bundle_in(project, bundle)?.ok()
}

/// Nodes copied apart from their scene, kept as a scene file holds them, so they read again among
/// whatever files there are when they are pasted.
#[derive(Clone)]
pub struct CopiedNodes(serde_json::Value);

impl CopiedNodes {
    pub fn of(reader: &FolderReader, nodes: &[SceneNode]) -> Option<CopiedNodes> {
        with_content(reader.scope().clone(), || scene::write_nodes(nodes))
            .0
            .ok()
            .map(CopiedNodes)
    }

    /// The nodes among `reader`'s paths.
    pub fn read(
        &self,
        reader: &FolderReader,
    ) -> Result<Vec<SceneNode>, Vec<(String, ContentProblem)>> {
        with_content(reader.scope().clone(), || scene::read_nodes(&self.0)).0
    }

    /// The nodes as a scene file holds them.
    pub fn into_json(self) -> serde_json::Value {
        self.0
    }

    /// The nodes as the text a scene file holds them in.
    pub fn text(&self) -> String {
        serde_json::to_string_pretty(&self.0).unwrap_or_default()
    }
}

/// A module node of a scene and its JSON pointer in the scene file.
#[derive(Clone)]
pub struct SceneModule {
    pub pointer: String,
    pub module: AreaModule,
}

/// The copy of a saved group a node is, when it is one.
pub fn copy_of(node: &SceneNode) -> Option<&GroupCopy> {
    match node.as_module() {
        Some(AreaModule::Group(copy)) => Some(copy),
        _ => None,
    }
}

/// A bundle's own modules in tree order, each also found at once by its pointer.
pub struct SceneModules {
    listed: Vec<SceneModule>,
    at: HashMap<String, usize>,
}

impl SceneModules {
    pub fn of(nodes: &[SceneNode]) -> SceneModules {
        let listed = modules(nodes);
        let at = listed
            .iter()
            .enumerate()
            .map(|(index, module)| (module.pointer.clone(), index))
            .collect();
        SceneModules { listed, at }
    }

    pub fn iter(&self) -> std::slice::Iter<'_, SceneModule> {
        self.listed.iter()
    }

    pub fn get(&self, pointer: &str) -> Option<&SceneModule> {
        self.at.get(pointer).map(|index| &self.listed[*index])
    }
}

pub fn modules(nodes: &[SceneNode]) -> Vec<SceneModule> {
    let mut found = Vec::new();
    walk(nodes, &mut |pointer, node| {
        if let SceneNode::Module(module) = node {
            found.push(SceneModule {
                pointer: pointer.to_owned(),
                module: (**module).clone(),
            });
        }
    });
    found
}

/// Every node of `nodes` in tree order with its pointer, groups before what they hold.
pub fn walk<'a>(nodes: &'a [SceneNode], visit: &mut impl FnMut(&str, &'a SceneNode)) {
    engine::systems::area::scene::walk(nodes, &mut |pointer, node, _| visit(pointer, node));
}

/// The first of `nodes`, however deep, that `is_sought` finds, with where it is.
pub fn find<'a>(
    nodes: &'a [SceneNode],
    is_sought: &impl Fn(&SceneNode) -> bool,
) -> Option<(String, &'a SceneNode)> {
    fn within<'a>(
        nodes: &'a [SceneNode],
        is_sought: &impl Fn(&SceneNode) -> bool,
        path: &mut Vec<usize>,
    ) -> Option<&'a SceneNode> {
        for (place, node) in nodes.iter().enumerate() {
            path.push(place);
            if is_sought(node) {
                return Some(node);
            }
            if let Some(found) = within(node.children(), is_sought, path) {
                return Some(found);
            }
            path.pop();
        }
        None
    }
    let mut path = Vec::new();
    let found = within(nodes, is_sought, &mut path)?;
    Some((pointer_of(&path), found))
}

/// Whether `node` is a group of the scene's own, which holds its things itself.
pub fn is_group(node: &SceneNode) -> bool {
    matches!(node, SceneNode::Group(_))
}

/// The node of `nodes` at `pointer`, to change.
pub fn node_mut<'a>(nodes: &'a mut [SceneNode], pointer: &str) -> Option<&'a mut SceneNode> {
    let path = path_of(pointer)?;
    let (last, folders) = path.split_last()?;
    let mut siblings = nodes;
    for &index in folders {
        siblings = match siblings.get_mut(index)? {
            SceneNode::Group(group) => &mut group.children,
            _ => return None,
        };
    }
    siblings.get_mut(*last)
}

/// The node of `nodes` at `pointer`.
pub fn node<'a>(nodes: &'a [SceneNode], pointer: &str) -> Option<&'a SceneNode> {
    let path = path_of(pointer)?;
    let (last, folders) = path.split_last()?;
    let mut siblings = nodes;
    for &index in folders {
        siblings = match siblings.get(index)? {
            SceneNode::Group(group) => &group.children,
            _ => return None,
        };
    }
    siblings.get(*last)
}

/// The module node of `nodes` at `pointer`.
pub(crate) fn module<'a>(nodes: &'a [SceneNode], pointer: &str) -> Option<&'a AreaModule> {
    node(nodes, pointer)?.as_module()
}

/// The folder holding the node at `pointer`, `""` for the top level, and the node's index in it.
pub(crate) fn place_of(pointer: &str) -> Option<(&str, usize)> {
    let cut = pointer.rfind('/')?;
    let index = pointer[cut + 1..].parse().ok()?;
    let folder = pointer[..cut].strip_suffix("/children").unwrap_or("");
    Some((folder, index))
}

/// The pointer of the node at `index` in `folder`, `""` for the top level.
pub(crate) fn child(folder: &str, index: usize) -> String {
    let mut spelt = String::new();
    spell_child(&mut spelt, folder, index);
    spelt
}

/// Adds to `spelt` the pointer of the node at `index` in `folder`, `""` for the top level.
pub(crate) fn spell_child(spelt: &mut String, folder: &str, index: usize) {
    let within = if folder.is_empty() { "" } else { "/children" };
    let _ = write!(spelt, "{folder}{within}/{index}");
}

/// The nodes of `folder`, `""` for the top level.
pub(crate) fn children_in<'a>(nodes: &'a [SceneNode], folder: &str) -> Option<&'a [SceneNode]> {
    if folder.is_empty() {
        return Some(nodes);
    }
    match node(nodes, folder)? {
        SceneNode::Group(group) => Some(&group.children),
        SceneNode::Module(_) => None,
    }
}

/// Calls `node` by `name`.
pub(crate) fn set_name(node: &mut SceneNode, name: String) {
    *node.name_mut() = Some(name);
}

/// A name for a new node among `siblings`: `base`, or `base (1)`, `base (2)`, the next free
/// number, when a sibling has it already.
pub(crate) fn free_name(base: &str, siblings: &[SceneNode]) -> String {
    let taken = |name: &str| {
        siblings
            .iter()
            .filter_map(SceneNode::name)
            .any(|known| known.eq_ignore_ascii_case(name))
    };
    let base = numbered(base).map_or(base, |(base, _)| base);
    if !taken(base) {
        return base.to_owned();
    }
    (1..)
        .map(|n| format!("{base} ({n})"))
        .find(|name| !taken(name))
        .expect("a free number")
}

/// A group called `name`, holding nothing.
pub fn group(name: String) -> SceneNode {
    SceneNode::Group(SceneGroup {
        name: Some(name),
        children: Vec::new(),
    })
}

/// Names each copy among `new` that has no name after its group, numbered past what
/// `holder` of `nodes` holds.
pub(crate) fn name_copies(
    nodes: &[SceneNode],
    holder: &str,
    new: &mut [SceneNode],
    reader: &FolderReader,
) {
    let mut siblings = children_in(nodes, holder).unwrap_or_default().to_vec();
    for node in new {
        let Some(AreaModule::Group(copy)) = node.as_module_mut() else {
            continue;
        };
        if copy.name.is_some() {
            continue;
        }
        let name = title_of_file(reader.path_of(copy.based_on).unwrap_or_default());
        copy.name = Some(free_name(&name, &siblings));
        siblings.push(node.clone());
    }
}

/// An edit of `bundle`'s scene: `change` changes its nodes and names the step, or answers `None` to
/// make no step.
pub(crate) fn scene_edit(
    editor: &Editor,
    bundle: &str,
    change: impl FnOnce(&mut SceneEdit) -> Option<String>,
) -> Option<ContentEdit> {
    let project = editor.project.as_ref()?;
    let read = bundle_of(editor, bundle)?;
    let mut label = None;
    let mut edit = ContentEdit::new(String::new());
    read.write(&mut edit, project, bundle, |nodes| {
        label = change(nodes);
    })
    .ok()?;
    edit.label = label?;
    Some(edit)
}

pub fn change_scene(
    editor: &mut Editor,
    bundle: &str,
    change: impl FnOnce(&mut SceneEdit) -> Option<String>,
) -> bool {
    scene_edit(editor, bundle, change).is_some_and(|edit| editor.apply(edit))
}

pub fn select(editor: &mut Editor, bundle: &str, pointers: Vec<String>) {
    editor.selection =
        RowSelection::parts(table_of(bundle).unwrap_or(AreaDef::TABLE), bundle, pointers);
}

/// Where the files hold `node` as they are.
pub(crate) fn place_in_files(editor: &Editor, node: &HeldNode) -> Option<String> {
    let project = editor.project.as_ref()?;
    let version = project.files.scene_version(node.bundle())?;
    node.place(project, version).ok()
}

/// Where moved nodes land among what a folder holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Landing {
    First,
    End,
    Before(String),
    After(String),
}

/// Where each node of a scene went in a change to it, so whatever names nodes by their pointers
/// can follow them.
#[derive(Clone, Default)]
pub struct Remap(Vec<NodeMove>);

impl Remap {
    pub fn new() -> Remap {
        Remap::default()
    }

    /// Whether the change moved no node.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Where `pointer` names a node after a change, none once the change took it away.
pub fn remapped(remap: &Remap, pointer: &str) -> Option<String> {
    Some(pointer_of(&follow_through(&remap.0, &path_of(pointer)?)?))
}

/// A scene being restructured through its edit, following where each node it is asked about,
/// and each node it adds, goes.
pub struct SceneTree<'e, 'n> {
    edit: &'e mut SceneEdit<'n>,
    followed: Vec<Option<NodePath>>,
}

/// A node a `SceneTree` follows.
#[derive(Clone, Copy)]
struct Followed(usize);

/// A node taken into the edit's hand to be put back elsewhere, with what follows it and where
/// below it.
struct Lifted {
    held: Held,
    followers: Vec<(usize, Vec<usize>)>,
}

impl<'e, 'n> SceneTree<'e, 'n> {
    pub fn new(edit: &'e mut SceneEdit<'n>) -> SceneTree<'e, 'n> {
        SceneTree {
            edit,
            followed: Vec::new(),
        }
    }

    pub fn nodes(&self) -> &[SceneNode] {
        self.edit.nodes()
    }

    /// Takes the nodes at `pointers` away, in the order given; those missing are skipped.
    pub fn remove(&mut self, pointers: &[String]) {
        let marks: Vec<Option<Followed>> = pointers.iter().map(|p| self.follow(p)).collect();
        for mark in marks.into_iter().flatten() {
            if let Some(path) = self.path(mark) {
                self.take(&path);
            }
        }
    }

    /// Puts a copy of each node at `pointers` right after it, made by `copy` and named apart
    /// from its siblings. Answers where the copies landed, in tree order.
    pub fn duplicate(
        &mut self,
        pointers: &[String],
        mut copy: impl FnMut(&SceneNode) -> SceneNode,
    ) -> Vec<String> {
        let marks: Vec<Followed> = pointers.iter().filter_map(|p| self.follow(p)).collect();
        let mut made = Vec::new();
        for mark in marks {
            let Some(path) = self.path(mark) else {
                continue;
            };
            let Some((&index, folder)) = path.split_last() else {
                continue;
            };
            let Some(original) = node_at(self.edit.nodes(), &path) else {
                continue;
            };
            let mut node = copy(original);
            if let Some(name) = original.name() {
                let siblings = siblings_at(self.edit.nodes(), folder).unwrap_or_default();
                set_name(&mut node, free_name(name, siblings));
            }
            if let Some(copy) = self.insert(folder, index + 1, node) {
                made.push(copy);
            }
        }
        self.pointers_in_order(made)
    }

    /// Adds `new` at the end of the top level, answering where each landed; a name a sibling there
    /// has already gets the next free number.
    pub fn append(&mut self, new: Vec<SceneNode>) -> Vec<String> {
        self.append_at(&[], new)
    }

    /// [`SceneTree::append`] at the end of `folder`, "" for the top level: refused where the scene
    /// holds no such group.
    pub fn append_in(&mut self, folder: &str, new: Vec<SceneNode>) -> Result<Vec<String>, String> {
        let folder = (self.folder_path(folder)).ok_or("The group it goes into is gone")?;
        Ok(self.append_at(&folder, new))
    }

    fn append_at(&mut self, folder: &[usize], new: Vec<SceneNode>) -> Vec<String> {
        let mut made = Vec::new();
        for mut node in new {
            let siblings = siblings_at(self.edit.nodes(), folder).unwrap_or_default();
            if let Some(name) = node.name().map(str::to_owned) {
                set_name(&mut node, free_name(&name, siblings));
            }
            let end = siblings.len();
            made.extend(self.insert(folder, end, node));
        }
        made.iter().filter_map(|&mark| self.pointer(mark)).collect()
    }

    /// Moves the nodes at `pointers` into `folder`, "" for the top level, landing as `at` says, in
    /// tree order; a name a sibling there has already gets the next free number. Answers where
    /// they landed, or `None` when the folder or the node it lands beside is among those moved.
    pub fn move_nodes(
        &mut self,
        pointers: &[String],
        folder: &str,
        at: &Landing,
    ) -> Option<Vec<String>> {
        let inside =
            |pointer: &str, of: &str| pointer == of || pointer.starts_with(&format!("{of}/"));
        if pointers.iter().any(|moved| inside(folder, moved)) {
            return None;
        }
        let anchor = match at {
            Landing::Before(pointer) | Landing::After(pointer) => Some(pointer.as_str()),
            _ => None,
        };
        if anchor.is_some_and(|anchor| pointers.iter().any(|moved| moved == anchor)) {
            return None;
        }
        let target = match folder {
            "" => None,
            folder => Some(self.follow(folder)?),
        };
        let anchor = match anchor {
            Some(anchor) => Some(self.follow(anchor)?),
            None => None,
        };
        let mut ordered: Vec<String> = pointers.to_vec();
        ordered.sort_by_key(|pointer| indices(pointer));
        ordered.dedup();
        ordered.retain(|pointer| {
            !pointers
                .iter()
                .any(|other| other != pointer && pointer.starts_with(&format!("{other}/")))
        });
        let marks: Vec<Followed> = ordered.iter().filter_map(|p| self.follow(p)).collect();
        let lifted: Vec<Lifted> = marks
            .iter()
            .filter_map(|&mark| self.lift(&self.path(mark)?))
            .collect();
        let folder = match target {
            Some(mark) => self.path(mark)?,
            None => Vec::new(),
        };
        let siblings = siblings_at(self.edit.nodes(), &folder)?.len();
        let anchor_at = anchor.and_then(|mark| Some(*self.path(mark)?.last()?));
        let start = match (at, anchor_at) {
            (Landing::First, _) => 0,
            (Landing::Before(_), Some(index)) => index,
            (Landing::After(_), Some(index)) => index + 1,
            _ => siblings,
        };
        for (index, lifted) in (start..).zip(lifted) {
            self.land_named(&folder, index, lifted);
        }
        Some(
            marks
                .iter()
                .filter_map(|&mark| self.pointer(mark))
                .collect(),
        )
    }

    /// Puts the nodes at `pointers` into a new group called `name`, in the deepest group
    /// holding them all, where the first of them is. Answers the new folder's pointer.
    pub fn group(&mut self, pointers: &[String], name: &str) -> Option<String> {
        let mut ordered: Vec<String> = pointers.to_vec();
        ordered.sort_by_key(|pointer| indices(pointer));
        let first = ordered.first()?.clone();
        let holder = holding_all(&ordered)?;
        let anchor = child_holding(&holder, &first)?;
        let (_, index) = place_of(&anchor)?;
        let moved: Vec<Followed> = ordered.iter().filter_map(|p| self.follow(p)).collect();
        let holder_path = self.folder_path(&holder)?;
        let made = group(free_name(
            name,
            siblings_at(self.edit.nodes(), &holder_path)?,
        ));
        let made = self.insert(&holder_path, index, made)?;
        let new_folder = self.pointer(made)?;
        let moved: Vec<String> = moved
            .iter()
            .filter_map(|&mark| self.pointer(mark))
            .collect();
        self.move_nodes(&moved, &new_folder, &Landing::End)?;
        self.pointer(made)
    }

    /// Takes away the folders at `pointers`, what each held taking its place in order.
    pub fn ungroup(&mut self, pointers: &[String]) {
        let folders: Vec<&String> = pointers
            .iter()
            .filter(|pointer| node(self.edit.nodes(), pointer).is_some_and(is_group))
            .collect();
        let marks: Vec<Followed> = folders
            .into_iter()
            .filter_map(|pointer| self.follow(pointer))
            .collect();
        for mark in marks {
            let Some(path) = self.path(mark) else {
                continue;
            };
            let Some((&index, holder)) = path.split_last() else {
                continue;
            };
            let holder = holder.to_vec();
            let held: Vec<Followed> = match node_at(self.edit.nodes(), &path) {
                Some(SceneNode::Group(group)) => (0..group.children.len())
                    .filter_map(|child| {
                        let mut at = path.clone();
                        at.push(child);
                        self.follow_path(at)
                    })
                    .collect(),
                _ => continue,
            };
            for (offset, child) in held.into_iter().enumerate() {
                let Some(lifted) = self.path(child).and_then(|at| self.lift(&at)) else {
                    continue;
                };
                self.land_named(&holder, index + offset, lifted);
            }
            if let Some(path) = self.path(mark) {
                self.take(&path);
            }
        }
    }

    /// Moves each node at `pointers` one place up (`-1`) or down (`1`) among its siblings,
    /// keeping them apart from each other's way.
    pub fn reorder(&mut self, pointers: &[String], step: i32) {
        let mut ordered: Vec<String> = pointers.to_vec();
        ordered.sort_by_key(|pointer| indices(pointer));
        if step > 0 {
            ordered.reverse();
        }
        let marks: Vec<Followed> = ordered.iter().filter_map(|p| self.follow(p)).collect();
        let mut taken: Vec<(Vec<usize>, usize)> = Vec::new();
        for mark in marks {
            let Some(path) = self.path(mark) else {
                continue;
            };
            let Some((&index, holder)) = path.split_last() else {
                continue;
            };
            let holder = holder.to_vec();
            let count = siblings_at(self.edit.nodes(), &holder).map_or(0, <[SceneNode]>::len);
            let to = index.checked_add_signed(step as isize);
            let blocked = |to: usize| {
                taken
                    .iter()
                    .any(|(other, at)| *other == holder && *at == to)
            };
            match to {
                Some(to) if to < count && !blocked(to) => {
                    if let Some(lifted) = self.lift(&path) {
                        self.land(&holder, to, lifted);
                    }
                    taken.push((holder, to));
                }
                _ => taken.push((holder, index)),
            }
        }
    }

    fn follow(&mut self, pointer: &str) -> Option<Followed> {
        let path = path_of(pointer)?;
        node_at(self.edit.nodes(), &path)?;
        self.follow_path(path)
    }

    fn follow_path(&mut self, path: Vec<usize>) -> Option<Followed> {
        if let Some(known) = self
            .followed
            .iter()
            .position(|known| known.as_ref() == Some(&path))
        {
            return Some(Followed(known));
        }
        self.followed.push(Some(path));
        Some(Followed(self.followed.len() - 1))
    }

    fn path(&self, mark: Followed) -> Option<Vec<usize>> {
        self.followed.get(mark.0)?.clone()
    }

    fn pointer(&self, mark: Followed) -> Option<String> {
        self.path(mark).map(|path| pointer_of(&path))
    }

    fn folder_path(&self, folder: &str) -> Option<Vec<usize>> {
        match folder {
            "" => Some(Vec::new()),
            folder => {
                let path = path_of(folder)?;
                matches!(node_at(self.edit.nodes(), &path)?, SceneNode::Group(_)).then_some(path)
            }
        }
    }

    fn pointers_in_order(&self, marks: Vec<Followed>) -> Vec<String> {
        let mut paths: Vec<Vec<usize>> = marks.iter().filter_map(|&mark| self.path(mark)).collect();
        paths.sort();
        paths.iter().map(|path| pointer_of(path)).collect()
    }

    /// Puts `node` at `index` of the folder at `holder`, following it.
    fn insert(&mut self, holder: &[usize], index: usize, node: SceneNode) -> Option<Followed> {
        let index = index.min(siblings_at(self.edit.nodes(), holder)?.len());
        let mut path = holder.to_vec();
        path.push(index);
        self.edit.insert(&path, node)?;
        self.shifted(holder, index, 1);
        self.followed.push(Some(path));
        Some(Followed(self.followed.len() - 1))
    }

    /// Takes the node at `path` away; what it held is followed no further.
    fn take(&mut self, path: &[usize]) -> Option<()> {
        let (&index, holder) = path.split_last()?;
        self.edit.remove(path)?;
        self.unfollow(path);
        self.shifted(holder, index + 1, -1);
        Some(())
    }

    /// Takes the node at `path` out to put it back elsewhere, with every node it and what it holds
    /// are followed by.
    fn lift(&mut self, path: &[usize]) -> Option<Lifted> {
        let followers: Vec<(usize, Vec<usize>)> = self
            .followed
            .iter()
            .enumerate()
            .filter_map(|(at, known)| {
                let known = known.as_ref()?;
                Some((at, known.strip_prefix(path)?.to_vec()))
            })
            .collect();
        let (&index, holder) = path.split_last()?;
        let held = self.edit.lift(path)?;
        self.unfollow(path);
        self.shifted(holder, index + 1, -1);
        Some(Lifted { held, followers })
    }

    /// Puts a lifted node at `index` of the folder at `holder`, its followers with it, named
    /// apart from its siblings there.
    fn land_named(&mut self, holder: &[usize], index: usize, lifted: Lifted) {
        let name = self
            .edit
            .held(lifted.held)
            .and_then(SceneNode::name)
            .zip(siblings_at(self.edit.nodes(), holder))
            .map(|(name, siblings)| free_name(name, siblings));
        let Some(index) = self.land(holder, index, lifted) else {
            return;
        };
        if name.is_some() {
            let mut at = holder.to_vec();
            at.push(index);
            self.edit.rename_at(&at, name);
        }
    }

    /// Puts a lifted node at `index` of the folder at `holder`, its followers with it; answers
    /// where among its siblings it landed.
    fn land(&mut self, holder: &[usize], index: usize, lifted: Lifted) -> Option<usize> {
        let index = index.min(siblings_at(self.edit.nodes(), holder)?.len());
        let mut at = holder.to_vec();
        at.push(index);
        self.edit.land(&at, lifted.held)?;
        self.shifted(holder, index, 1);
        for (follower, below) in lifted.followers {
            let mut path = at.clone();
            path.extend(below);
            self.followed[follower] = Some(path);
        }
        Some(index)
    }

    /// Follows no further the node at `path` and what it holds.
    fn unfollow(&mut self, path: &[usize]) {
        for followed in &mut self.followed {
            if followed
                .as_ref()
                .is_some_and(|known| known.starts_with(path))
            {
                *followed = None;
            }
        }
    }

    /// Shifts by `by` every followed node at or after `index` in the folder at `holder`.
    fn shifted(&mut self, holder: &[usize], index: usize, by: isize) {
        let depth = holder.len();
        for path in self.followed.iter_mut().flatten() {
            if path.len() > depth && path.starts_with(holder) && path[depth] >= index {
                path[depth] = path[depth].saturating_add_signed(by);
            }
        }
    }
}

/// Makes `change` to `nodes` through a `SceneTree` and answers where every node went, by pointer,
/// so whatever names nodes by their pointers can follow them.
pub fn restructure<R>(
    scene: &mut SceneEdit,
    change: impl FnOnce(&mut SceneTree) -> R,
) -> (R, Remap) {
    let from = scene.moves().len();
    let out = change(&mut SceneTree::new(scene));
    (out, Remap(scene.moves()[from..].to_vec()))
}

/// Sorts `pointers` into the order their nodes stand in the scene, depth first.
pub(crate) fn sort_in_scene_order(pointers: &mut [String]) {
    pointers.sort_by_key(|pointer| indices(pointer));
}

/// How many groups hold the node at `pointer`.
pub fn depth(pointer: &str) -> usize {
    pointer.matches("/children/").count()
}

/// How deep the folders inside `node` go, 0 when it holds none.
pub(crate) fn folders_inside(node: &SceneNode) -> usize {
    match node {
        SceneNode::Group(group) => group
            .children
            .iter()
            .filter(|child| is_group(child))
            .map(|child| 1 + folders_inside(child))
            .max()
            .unwrap_or(0),
        _ => 0,
    }
}

/// The deepest folder holding every node at `pointers`, "" for the top level.
fn holding_all(pointers: &[String]) -> Option<String> {
    let (mut folder, _) = place_of(pointers.first()?)?;
    while !pointers
        .iter()
        .all(|pointer| folder.is_empty() || pointer.starts_with(&format!("{folder}/")))
    {
        folder = place_of(folder)?.0;
    }
    Some(folder.to_owned())
}

/// The node directly in `folder` that is `pointer` or holds it.
fn child_holding(folder: &str, pointer: &str) -> Option<String> {
    let prefix = match folder {
        "" => "/".to_owned(),
        folder => format!("{folder}/children/"),
    };
    let rest = pointer.strip_prefix(&prefix)?;
    let index = rest.split('/').next()?;
    Some(format!("{prefix}{index}"))
}

fn indices(pointer: &str) -> Vec<usize> {
    pointer
        .split('/')
        .filter_map(|segment| segment.parse().ok())
        .collect()
}

fn siblings_at<'a>(nodes: &'a [SceneNode], holder: &[usize]) -> Option<&'a [SceneNode]> {
    let mut siblings = nodes;
    for &index in holder {
        siblings = match siblings.get(index)? {
            SceneNode::Group(group) => &group.children,
            _ => return None,
        };
    }
    Some(siblings)
}
